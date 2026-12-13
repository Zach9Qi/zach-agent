use std::sync::Arc;
use std::time::Duration;

use agent_core::{SecretString, Storage};
use agent_runtime::{
    AttachmentDataStatusDto, AuthModeDto, CancelRunInput, ChatMessageRoleDto, ChatRuntime,
    ChatStreamEvent, CompactSessionInput, GetAttachmentDataInput, ImageAttachmentInput,
    InMemoryStorage, IpcErrorCode, ModelOverrideDto, RewindSessionInput, RunFinishedOutcomeDto,
    SaveProviderProfileInput, SendMessageInput, SessionIdInput,
};
use serde_json::Value;
use tokio::sync::Notify;

use crate::common::http_mock::{MockReply, anthropic_sse_text, capture_channel, spawn_http_server};
use crate::common::{MemoryDriver, TestCredentialStore, no_proxy_client};

use super::support::{
    TEST_CUSTOM_PROFILE_ID, TEST_MODEL, TEST_PROFILE_NAME, anthropic_profile_input, gated_text_sse,
    temp_dir,
};

const VALID_1X1_PNG_B64: &str = "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR42mNk+M9QDwADhgGAWjR9awAAAABJRU5ErkJggg==";

fn sample_png_input(name: &str) -> ImageAttachmentInput {
    ImageAttachmentInput {
        filename: name.to_owned(),
        media_type: "image/png".to_owned(),
        base64_data: VALID_1X1_PNG_B64.to_owned(),
    }
}

#[tokio::test]
async fn atomic_pure_image_turn_emits_persisted_supports_rewind_and_validates_get_attachment_data()
{
    let tmp = temp_dir("img-atomic");
    let storage = Arc::new(InMemoryStorage::new());
    let driver = Arc::new(MemoryDriver::default());
    let creds = Arc::new(TestCredentialStore::with_driver("img-test", driver));
    let (base_url, recorded) =
        spawn_http_server(vec![MockReply::sse(anthropic_sse_text("图1收到"))]).await;

    let runtime = Arc::new(
        ChatRuntime::with_components(tmp.config_dir(), creds, no_proxy_client())
            .unwrap()
            .with_storage(Arc::clone(&storage) as Arc<dyn Storage>),
    );
    runtime
        .save_provider_profile(anthropic_profile_input(
            TEST_MODEL,
            base_url,
            AuthModeDto::ApiKey,
            Some(SecretString::new("sk-ant-valid-001")),
            false,
        ))
        .await
        .unwrap();

    // 纯图片首轮发送：允许 content 为空，标题回退为清洗后文件名，StartRunAck 返回权威附件元数据
    let (sink, cap) = capture_channel(Some(Arc::clone(&runtime)));
    let ack = runtime
        .send_message(
            SendMessageInput {
                session_id: None,
                content: "   ".into(),
                workspace_root: None,
                approval_mode: None,
                attachments: vec![sample_png_input("dir/bug [1]|v2.png")],
                referenced_attachment_ids: Vec::new(),
            },
            sink,
        )
        .await
        .expect("纯图发送应成功");
    assert_eq!(ack.attachments.len(), 1);
    assert_eq!(ack.attachments[0].seq_no, 1);
    assert_eq!(ack.attachments[0].message_seq, 0);
    assert_eq!(ack.attachments[0].filename, "bug 1v2.png");

    let events = cap.wait_finished().await;
    assert!(events.iter().any(|ev| matches!(
        &ev.event,
        ChatStreamEvent::UserMessageCommitted { turn_seq: 0, .. }
    )));
    assert!(matches!(
        &events.last().unwrap().event,
        ChatStreamEvent::RunFinished {
            outcome: RunFinishedOutcomeDto::Completed,
            ..
        }
    ));

    // Provider 收到交错文本锚点 + Base64 图片（不含空 Text 块）
    {
        let reqs = recorded.lock().unwrap();
        assert_eq!(reqs.len(), 1);
        let body0: Value = serde_json::from_str(&reqs[0].body).unwrap();
        let user_content = body0["messages"][0]["content"].as_array().unwrap();
        assert_eq!(user_content.len(), 2);
        assert_eq!(
            user_content[0]["text"],
            "[Image #1 | filename: bug 1v2.png]"
        );
        assert_eq!(user_content[1]["type"], "image");
    }

    let detail = runtime
        .get_session_detail(SessionIdInput {
            session_id: ack.session_id.clone(),
        })
        .await
        .unwrap();
    assert_eq!(detail.session.title, "bug 1v2.png");
    assert_eq!(detail.messages[0].content, "");
    assert_eq!(detail.messages[0].attachments.len(), 1);
    assert_eq!(detail.messages[0].attachments[0].id, ack.attachments[0].id);

    // get_attachment_data 校验会话归属
    let data = runtime
        .get_attachment_data(GetAttachmentDataInput {
            session_id: ack.session_id.clone(),
            attachment_id: ack.attachments[0].id.clone(),
        })
        .await
        .unwrap();
    assert_eq!(data.status, AttachmentDataStatusDto::Active);
    assert!(
        data.data_url
            .as_deref()
            .unwrap()
            .starts_with("data:image/png;base64,")
    );

    let wrong_session_err = runtime
        .get_attachment_data(GetAttachmentDataInput {
            session_id: "other-session".into(),
            attachment_id: ack.attachments[0].id.clone(),
        })
        .await
        .expect_err("错误会话查询附件必须被拒绝");
    assert_eq!(wrong_session_err.code, IpcErrorCode::InvalidInput);

    // 当场 rewind_session 可用且同步回收附件与 blob
    let rewind = runtime
        .rewind_session(RewindSessionInput {
            session_id: ack.session_id.clone(),
            message_id: detail.messages[0].id.clone(),
        })
        .await
        .unwrap();
    assert!(rewind.detail.messages.is_empty());
    assert!(
        storage
            .list_session_attachments(&ack.session_id)
            .await
            .unwrap()
            .is_empty()
    );
}

async fn setup_vision_profile(runtime: &ChatRuntime, base_url: &str) {
    let profile = SaveProviderProfileInput {
        id: TEST_CUSTOM_PROFILE_ID.into(),
        name: TEST_PROFILE_NAME.into(),
        preset: agent_runtime::ProviderPresetIdDto::Custom,
        custom: Some(agent_runtime::CustomConnectionDto {
            protocol: agent_runtime::ProtocolKindDto::AnthropicMessages,
            base_url: base_url.to_owned(),
            auth_mode: Some(AuthModeDto::ApiKey),
            include_usage: None,
        }),
        max_output_tokens: None,
        synced_models: Vec::new(),
        custom_models: vec!["vision-model".into(), "text-only-model".into()],
        api_key: Some(SecretString::new("sk-ant-valid-002")),
        clear_api_key: false,
        activate: Some(true),
        preferred_model: Some("vision-model".into()),
        model_overrides: [(
            "text-only-model".into(),
            ModelOverrideDto {
                display_name: None,
                context_window: None,
                max_output_tokens: None,
                pricing: None,
                supports_vision: Some(false),
            },
        )]
        .into_iter()
        .collect(),
    };
    runtime
        .save_provider_profile(profile)
        .await
        .expect("保存视觉测试配置失败");
}

async fn send_text_turn(runtime: &ChatRuntime, sid: &str, content: &str) {
    let (sink, capture) = capture_channel(None);
    runtime
        .send_message(
            SendMessageInput {
                session_id: Some(sid.to_owned()),
                content: content.to_owned(),
                ..Default::default()
            },
            sink,
        )
        .await
        .expect("发送文本消息失败");
    capture.wait_finished().await;
}

#[tokio::test]
async fn non_vision_model_guards_new_image_and_downgrades_active_history() {
    let tmp = temp_dir("img-nonvision");
    let storage = Arc::new(InMemoryStorage::new());
    let driver = Arc::new(MemoryDriver::default());
    let creds = Arc::new(TestCredentialStore::with_driver("img-nonvision", driver));
    let (base_url, recorded) = spawn_http_server(vec![
        MockReply::sse(anthropic_sse_text("第1轮看图完成")),
        MockReply::sse(anthropic_sse_text("第2轮非视觉降级完成")),
    ])
    .await;

    let runtime = Arc::new(
        ChatRuntime::with_components(tmp.config_dir(), creds, no_proxy_client())
            .unwrap()
            .with_storage(Arc::clone(&storage) as Arc<dyn Storage>),
    );
    setup_vision_profile(&runtime, &base_url).await;

    let (s1, c1) = capture_channel(None);
    let ack1 = runtime
        .send_message(
            SendMessageInput {
                session_id: None,
                content: "看下 err.png".into(),
                attachments: vec![sample_png_input("err.png")],
                ..Default::default()
            },
            s1,
        )
        .await
        .unwrap();
    c1.wait_finished().await;

    runtime
        .set_active_model(agent_runtime::SetActiveModelInput {
            profile_id: TEST_CUSTOM_PROFILE_ID.into(),
            model: "text-only-model".into(),
        })
        .await
        .unwrap();

    // 非视觉发新图必须前置拒绝
    let (s_bad, _c_bad) = capture_channel(None);
    let err_new = runtime
        .send_message(
            SendMessageInput {
                session_id: Some(ack1.session_id.clone()),
                content: "新图".into(),
                attachments: vec![sample_png_input("x.png")],
                ..Default::default()
            },
            s_bad,
        )
        .await
        .expect_err("非视觉模型携带新图必须前置拒绝");
    assert_eq!(err_new.code, IpcErrorCode::InvalidInput);

    // 仍在活跃窗口中的历史图在非视觉模型纯文本追问下允许发送并降级为 omitted 文本
    let (s2, c2) = capture_channel(None);
    runtime
        .send_message(
            SendMessageInput {
                session_id: Some(ack1.session_id),
                content: "总结刚才错误".into(),
                ..Default::default()
            },
            s2,
        )
        .await
        .expect("活跃窗口旧图切换非视觉发纯文本应降级放行");
    c2.wait_finished().await;

    let reqs = recorded.lock().unwrap();
    assert!(
        reqs[1]
            .body
            .contains("omitted: active model does not support vision")
    );
}

#[tokio::test]
async fn cross_compaction_reattach_prefix_stability_non_vision_guard_and_retention() {
    let tmp = temp_dir("img-reattach");
    let storage = Arc::new(InMemoryStorage::new());
    let driver = Arc::new(MemoryDriver::default());
    let creds = Arc::new(TestCredentialStore::with_driver("img-reattach", driver));
    let (base_url, recorded) = spawn_http_server(vec![
        MockReply::sse(anthropic_sse_text("第1轮看图完成")),
        MockReply::sse(anthropic_sse_text("第2轮追问完成")),
        // 第3轮 compact_session 摘要调用
        MockReply::sse(anthropic_sse_text(
            "## 当前目标与约束\n排查 [Image #1 | err.png]\n## 已完成进展与关键决策\n无\n## 涉及文件与变更\n无\n## 未解决问题与下一步\n无\n## 用户指定保留重点\n无",
        )),
        // 第4轮 切非视觉发自由文本 `#1`（无 referencedAttachmentIds），不得误触发回注或拦截
        MockReply::sse(anthropic_sse_text("非视觉自由文本正常完成")),
        // 第5轮 切回视觉并显式带 referencedAttachmentIds 回注
        MockReply::sse(anthropic_sse_text("回注看图完成")),
        // 第6轮 再次文本追问：回注消息留在活跃窗口，前缀保持稳定
        MockReply::sse(anthropic_sse_text("二连追问完成")),
    ])
    .await;

    let runtime = Arc::new(
        ChatRuntime::with_components(tmp.config_dir(), creds, no_proxy_client())
            .unwrap()
            .with_storage(Arc::clone(&storage) as Arc<dyn Storage>),
    );
    setup_vision_profile(&runtime, &base_url).await;

    let (s1, c1) = capture_channel(None);
    let mut input1 = SendMessageInput {
        session_id: None,
        content: "看下 err.png".into(),
        ..Default::default()
    };
    input1.attachments.push(sample_png_input("err.png"));
    let ack1 = runtime.send_message(input1, s1).await.unwrap();
    c1.wait_finished().await;
    let sid = ack1.session_id.clone();
    let att1 = ack1.attachments[0].clone();

    send_text_turn(&runtime, &sid, "再看下下文").await;

    runtime
        .compact_session(CompactSessionInput {
            session_id: sid.clone(),
            focus: None,
        })
        .await
        .unwrap();
    runtime
        .set_active_model(agent_runtime::SetActiveModelInput {
            profile_id: TEST_CUSTOM_PROFILE_ID.into(),
            model: "text-only-model".into(),
        })
        .await
        .unwrap();

    // 1) 自由文本提及 "修复 PR #1"（无 referencedAttachmentIds）：不得误阻断也不得回注
    send_text_turn(&runtime, &sid, "修复 PR #1").await;

    // 2) 非视觉显式带 referencedAttachmentIds 命中已退出窗口的未过期图：必须前置拒绝
    let (s_bad_ref, _) = capture_channel(None);
    let err_reattach = runtime
        .send_message(
            SendMessageInput {
                session_id: Some(sid.clone()),
                content: "看回图 1".into(),
                referenced_attachment_ids: vec![att1.id.clone()],
                ..Default::default()
            },
            s_bad_ref,
        )
        .await
        .expect_err("非视觉显式引用已出窗未过期图必须前置拒绝");
    assert_eq!(err_reattach.code, IpcErrorCode::InvalidInput);

    // 3) 切回视觉模型并显式引用 att1.id -> 持久化 reattached: true 且投影不重复挂载
    runtime
        .set_active_model(agent_runtime::SetActiveModelInput {
            profile_id: TEST_CUSTOM_PROFILE_ID.into(),
            model: "vision-model".into(),
        })
        .await
        .unwrap();

    let (s5, c5) = capture_channel(None);
    let ack5 = runtime
        .send_message(
            SendMessageInput {
                session_id: Some(sid.clone()),
                content: "再次对比图片".into(),
                referenced_attachment_ids: vec![att1.id.clone(), att1.id.clone()],
                ..Default::default()
            },
            s5,
        )
        .await
        .unwrap();
    c5.wait_finished().await;
    assert!(
        ack5.attachments.is_empty(),
        "纯回注不新建 session_attachments"
    );

    send_text_turn(&runtime, &sid, "继续追问").await;

    // 核查请求体序列：idx 3 = 自由文本 #1（无回注），idx 4 = 显式回注，idx 5 = 同窗口追问前缀稳定
    {
        let reqs = recorded.lock().unwrap();
        assert!(!reqs[3].body.contains("[Re-attached Image #1"));
        assert!(
            reqs[4]
                .body
                .contains("[Re-attached Image #1 | filename: err.png]")
        );
        let body5: Value = serde_json::from_str(&reqs[4].body).unwrap();
        let body6: Value = serde_json::from_str(&reqs[5].body).unwrap();
        let reattached_msg_in_5 = body5["messages"].as_array().unwrap().last().unwrap();
        let reattached_msg_in_6 = body6["messages"]
            .as_array()
            .unwrap()
            .iter()
            .find(|m| m.to_string().contains("[Re-attached Image #1"))
            .unwrap();
        assert_eq!(
            reattached_msg_in_5, reattached_msg_in_6,
            "跨多轮前缀必须稳定以保 Prompt Cache"
        );
    }

    // 核查 session_projection 仅 Turn 1 带 attachments
    let detail = runtime
        .get_session_detail(SessionIdInput { session_id: sid })
        .await
        .unwrap();
    let msgs_with_att: Vec<_> = detail
        .messages
        .iter()
        .filter(|m| !m.attachments.is_empty())
        .collect();
    assert_eq!(msgs_with_att.len(), 1);
    assert_eq!(msgs_with_att[0].attachments[0].seq_no, 1);
}

#[tokio::test]
async fn non_vision_model_allows_evicted_reattached_history_after_compaction() {
    let tmp = temp_dir("img-nonvision-evicted");
    let storage = Arc::new(InMemoryStorage::new());
    let driver = Arc::new(MemoryDriver::default());
    let creds = Arc::new(TestCredentialStore::with_driver("img-evicted", driver));
    let (base_url, recorded) = spawn_http_server(vec![
        MockReply::sse(anthropic_sse_text("看图完成")),
        MockReply::sse(anthropic_sse_text(
            "## 当前目标与约束\n排查 [Image #1 | err.png]\n## 已完成进展与关键决策\n无\n## 涉及文件与变更\n无\n## 未解决问题与下一步\n无\n## 用户指定保留重点\n无",
        )),
        MockReply::sse(anthropic_sse_text("LRU清理后放行")),
    ])
    .await;

    let runtime = Arc::new(
        ChatRuntime::with_components(tmp.config_dir(), creds, no_proxy_client())
            .unwrap()
            .with_storage(Arc::clone(&storage) as Arc<dyn Storage>),
    );
    setup_vision_profile(&runtime, &base_url).await;

    let (s1, c1) = capture_channel(None);
    let ack1 = runtime
        .send_message(
            SendMessageInput {
                session_id: None,
                content: "看下 err.png".into(),
                attachments: vec![sample_png_input("err.png")],
                ..Default::default()
            },
            s1,
        )
        .await
        .unwrap();
    c1.wait_finished().await;
    let sid = ack1.session_id.clone();

    runtime
        .compact_session(CompactSessionInput {
            session_id: sid.clone(),
            focus: None,
        })
        .await
        .unwrap();
    storage.cleanup_attachments(0, &[]).await.unwrap();
    runtime
        .set_active_model(agent_runtime::SetActiveModelInput {
            profile_id: TEST_CUSTOM_PROFILE_ID.into(),
            model: "text-only-model".into(),
        })
        .await
        .unwrap();

    let (s2, c2) = capture_channel(None);
    runtime
        .send_message(
            SendMessageInput {
                session_id: Some(sid),
                content: "LRU清理后引用旧图继续追问".into(),
                referenced_attachment_ids: vec![ack1.attachments[0].id.clone()],
                ..Default::default()
            },
            s2,
        )
        .await
        .expect("LRU 清理后的 referencedAttachmentIds 在非视觉模型下必须放行");
    c2.wait_finished().await;
    assert!(
        recorded
            .lock()
            .unwrap()
            .last()
            .unwrap()
            .body
            .contains("LRU清理后引用旧图继续追问")
    );
}

#[tokio::test]
async fn lru_cleaned_attachment_preserves_history_projection_and_returns_missing_status() {
    let tmp = temp_dir("img-lru-missing");
    let storage = Arc::new(InMemoryStorage::new());
    let driver = Arc::new(MemoryDriver::default());
    let creds = Arc::new(TestCredentialStore::with_driver("img-lru-missing", driver));
    let (base_url, _) = spawn_http_server(vec![
        MockReply::sse(anthropic_sse_text("ok1")),
        MockReply::sse(anthropic_sse_text("ok2")),
    ])
    .await;
    let runtime = Arc::new(
        ChatRuntime::with_components(tmp.config_dir(), creds, no_proxy_client())
            .unwrap()
            .with_storage(Arc::clone(&storage) as Arc<dyn Storage>),
    );
    runtime
        .save_provider_profile(anthropic_profile_input(
            TEST_MODEL,
            base_url,
            AuthModeDto::ApiKey,
            Some(SecretString::new("sk-ant-valid-lru")),
            false,
        ))
        .await
        .unwrap();

    let (s1, c1) = capture_channel(None);
    let ack1 = runtime
        .send_message(
            SendMessageInput {
                session_id: None,
                content: "历史截图".into(),
                attachments: vec![sample_png_input("legacy.png")],
                ..Default::default()
            },
            s1,
        )
        .await
        .unwrap();
    c1.wait_finished().await;

    let (s2, c2) = capture_channel(None);
    let ack2 = runtime
        .send_message(
            SendMessageInput {
                session_id: None,
                content: "另一会话".into(),
                attachments: Vec::new(),
                ..Default::default()
            },
            s2,
        )
        .await
        .unwrap();
    c2.wait_finished().await;

    // 通过 LRU 直接删除 session_attachments 引用行，模拟历史附件已被空间配额清理
    let report = storage.cleanup_attachments(0, &[]).await.unwrap();
    assert_eq!(report.deleted_attachments, 1);

    let detail = runtime
        .get_session_detail(SessionIdInput {
            session_id: ack1.session_id.clone(),
        })
        .await
        .unwrap();
    assert_eq!(detail.messages[0].attachments.len(), 1);
    assert_eq!(detail.messages[0].attachments[0].id, ack1.attachments[0].id);
    assert_eq!(detail.messages[0].attachments[0].seq_no, 1);
    assert_eq!(detail.messages[0].attachments[0].filename, "legacy.png");
    assert_eq!(detail.messages[0].attachments[0].byte_size, 70);
    assert_eq!(
        (
            detail.messages[0].attachments[0].width,
            detail.messages[0].attachments[0].height
        ),
        (1, 1)
    );

    let data = runtime
        .get_attachment_data(GetAttachmentDataInput {
            session_id: ack1.session_id.clone(),
            attachment_id: ack1.attachments[0].id.clone(),
        })
        .await
        .unwrap();
    assert_eq!(data.status, AttachmentDataStatusDto::Missing);
    assert!(data.data_url.is_none());

    let cross_err = runtime
        .get_attachment_data(GetAttachmentDataInput {
            session_id: ack2.session_id,
            attachment_id: ack1.attachments[0].id.clone(),
        })
        .await
        .unwrap_err();
    assert_eq!(cross_err.code, IpcErrorCode::InvalidInput);

    let _ = runtime.cleanup_attachments_now().await.unwrap();
}

#[tokio::test]
async fn overflow_recovery_rehydrates_image_refs_deterministically_and_bad_attachment_leaves_no_orphan()
 {
    let tmp = temp_dir("img-overflow");
    let storage = Arc::new(InMemoryStorage::new());
    let driver = Arc::new(MemoryDriver::default());
    let creds = Arc::new(TestCredentialStore::with_driver("img-overflow", driver));
    let overflow_err = serde_json::json!({
        "type": "error",
        "error": {
            "type": "invalid_request_error",
            "message": "prompt is too long: 210000 tokens > 200000 maximum"
        }
    })
    .to_string();
    let (base_url, recorded) = spawn_http_server(vec![
        MockReply::sse(anthropic_sse_text("第1轮完成")),
        MockReply::error(400, overflow_err),
        // OverflowRecovery 自动压缩摘要请求
        MockReply::sse(anthropic_sse_text(
            "## 当前目标与约束\n保留 [Image #1 | first.png]\n## 已完成进展与关键决策\n无\n## 涉及文件与变更\n无\n## 未解决问题与下一步\n无\n## 用户指定保留重点\n无",
        )),
        // 压缩重算后第 2 轮重放请求
        MockReply::sse(anthropic_sse_text("超窗恢复后完成")),
    ])
    .await;

    let runtime = Arc::new(
        ChatRuntime::with_components(tmp.config_dir(), creds, no_proxy_client())
            .unwrap()
            .with_storage(Arc::clone(&storage) as Arc<dyn Storage>),
    );
    runtime
        .save_provider_profile(anthropic_profile_input(
            TEST_MODEL,
            base_url,
            AuthModeDto::ApiKey,
            Some(SecretString::new("sk-ant-valid-003")),
            false,
        ))
        .await
        .unwrap();

    // 非法图片入参前置拒绝且绝不建空会话或残留附件
    let (s_bad, _) = capture_channel(None);
    let err = runtime
        .send_message(
            SendMessageInput {
                session_id: None,
                content: "非法图片".into(),
                attachments: vec![ImageAttachmentInput {
                    filename: "bad.png".into(),
                    media_type: "image/png".into(),
                    base64_data: "not!valid!base64".into(),
                }],
                ..Default::default()
            },
            s_bad,
        )
        .await
        .expect_err("非法 Base64 图片必须拒绝");
    assert_eq!(err.code, IpcErrorCode::InvalidInput);
    assert!(storage.list_sessions().await.unwrap().is_empty());

    // Turn 1: 带图发送
    let (s1, c1) = capture_channel(None);
    let ack1 = runtime
        .send_message(
            SendMessageInput {
                session_id: None,
                content: "先看图1".into(),
                attachments: vec![sample_png_input("first.png")],
                ..Default::default()
            },
            s1,
        )
        .await
        .unwrap();
    c1.wait_finished().await;

    // Turn 2: 携带新图 #2 并触发同步 Path-1 OverflowRecovery
    let (s2, c2) = capture_channel(None);
    let ack2 = runtime
        .send_message(
            SendMessageInput {
                session_id: Some(ack1.session_id.clone()),
                content: "再看图2触发超窗恢复".into(),
                attachments: vec![sample_png_input("second.png")],
                ..Default::default()
            },
            s2,
        )
        .await
        .unwrap();
    assert_eq!(ack2.attachments[0].seq_no, 2);
    let events2 = c2.wait_finished().await;
    assert!(matches!(
        &events2.last().unwrap().event,
        ChatStreamEvent::RunFinished {
            outcome: RunFinishedOutcomeDto::Completed,
            ..
        }
    ));

    let reqs = recorded.lock().unwrap();
    assert_eq!(reqs.len(), 4);
    // 恢复后的重放请求仍包含已水化的图片 #2 且不发未水化 ImageRef
    assert!(reqs[3].body.contains("[Image #2 | filename: second.png]"));
    assert!(
        reqs[3].body.contains("[Image #1 | first.png]")
            || reqs[2].body.contains("[Image #1 | first.png]")
    );
}

#[tokio::test]
async fn image_turn_immediate_cancel_leaves_no_orphan_and_allows_rewind() {
    let tmp = temp_dir("img-cancel");
    let storage = Arc::new(InMemoryStorage::new());
    let driver = Arc::new(MemoryDriver::default());
    let creds = Arc::new(TestCredentialStore::with_driver("img-cancel", driver));
    let entered = Arc::new(Notify::new());
    let release = Arc::new(Notify::new());
    let (base_url, _) = spawn_http_server(vec![gated_text_sse(
        "m_img_cancel",
        "被取消的带图回复",
        Arc::clone(&entered),
        Arc::clone(&release),
    )])
    .await;

    let runtime = Arc::new(
        ChatRuntime::with_components(tmp.config_dir(), creds, no_proxy_client())
            .unwrap()
            .with_storage(Arc::clone(&storage) as Arc<dyn Storage>),
    );
    runtime
        .save_provider_profile(anthropic_profile_input(
            TEST_MODEL,
            base_url,
            AuthModeDto::ApiKey,
            Some(SecretString::new("sk-ant-img-cancel")),
            false,
        ))
        .await
        .unwrap();

    let (ch, cap) = capture_channel(Some(Arc::clone(&runtime)));
    let ack = runtime
        .send_message(
            SendMessageInput {
                session_id: None,
                content: "取消测试图".into(),
                attachments: vec![sample_png_input("cancel.png")],
                ..Default::default()
            },
            ch,
        )
        .await
        .unwrap();
    assert_eq!(ack.attachments.len(), 1);
    tokio::time::timeout(Duration::from_secs(3), entered.notified())
        .await
        .expect("挂起 SSE 流应已进入请求");

    let cancelled = runtime
        .cancel_run(CancelRunInput {
            session_id: ack.session_id.clone(),
            run_id: Some(ack.run_id.clone()),
        })
        .unwrap();
    assert!(cancelled.accepted);

    let envs = cap.wait_finished().await;
    assert!(
        !cap.lock_active_at_finish
            .load(std::sync::atomic::Ordering::SeqCst)
    );
    assert!(matches!(
        envs.last().unwrap().event,
        ChatStreamEvent::RunFinished {
            outcome: RunFinishedOutcomeDto::Cancelled,
            ..
        }
    ));
    assert!(
        envs.iter().any(|e| matches!(
            e.event,
            ChatStreamEvent::UserMessageCommitted { turn_seq: 0, .. }
        )),
        "pre_persisted_user_seq=Some(0) 取消前仍须发出 UserMessageCommitted"
    );
    release.notify_one();

    let detail = runtime
        .get_session_detail(SessionIdInput {
            session_id: ack.session_id.clone(),
        })
        .await
        .unwrap();
    assert_eq!(detail.messages.len(), 2);
    assert_eq!(detail.messages[0].role, ChatMessageRoleDto::User);
    assert_eq!(detail.messages[0].attachments.len(), 1);
    assert_eq!(detail.messages[0].attachments[0].id, ack.attachments[0].id);
    assert_eq!(detail.messages[1].role, ChatMessageRoleDto::Assistant);
    assert_eq!(
        detail.messages[1].status,
        Some(RunFinishedOutcomeDto::Cancelled)
    );
    assert!(detail.messages[1].attachments.is_empty());
    assert_eq!(
        storage
            .list_session_attachments(&ack.session_id)
            .await
            .unwrap()
            .len(),
        1
    );

    let rewind = runtime
        .rewind_session(RewindSessionInput {
            session_id: ack.session_id.clone(),
            message_id: detail.messages[0].id.clone(),
        })
        .await
        .unwrap();
    assert!(rewind.detail.messages.is_empty());
    assert!(
        storage
            .list_session_attachments(&ack.session_id)
            .await
            .unwrap()
            .is_empty()
    );
}
