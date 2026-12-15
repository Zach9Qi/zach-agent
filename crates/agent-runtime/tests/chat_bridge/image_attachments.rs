use std::io::Cursor;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::{Duration, Instant};

use agent_core::{
    AttachmentBlob, AttachmentCleanupReport, AttachmentMessageBuilder, CompactionRecord,
    FileSnapshotRecord, MAX_TOOL_IMAGE_BYTES, NewAttachment, ProtocolKind, SecretString,
    SessionAttachmentRecord, SessionRecord, Storage, StoredMessage, TraceEntry, TurnOutcomeRecord,
    UserAttachmentInput, compute_outbound_image_dimensions, decode_base64_strict,
    message_contains_inline_base64, outbound_image_max_edge, tool_output_contains_inline_base64,
};
use agent_runtime::{
    ApprovalMode, AuthModeDto, CancelRunInput, ChatMessageRoleDto, ChatRuntime, ChatStreamEvent,
    CompactSessionInput, ImageAttachmentInput, InMemoryStorage, IpcErrorCode, RewindSessionInput,
    RunFinishedOutcomeDto, SaveProviderProfileInput, SendMessageInput, SessionIdInput,
    SetActiveModelInput, ToolImageRefDto, ToolResultContentDto,
};
use base64::Engine as _;
use base64::engine::general_purpose::STANDARD as BASE64_STANDARD;
use context_manager::{IMAGE_TOKEN_ESTIMATE, estimate_image_tokens};
use image::{DynamicImage, GenericImageView, ImageBuffer, ImageFormat, Rgb};
use serde_json::Value;
use tokio::sync::Notify;

use crate::common::http_mock::{MockReply, anthropic_sse_text, capture_channel, spawn_http_server};
use crate::common::{MemoryDriver, TestCredentialStore, no_proxy_client};

use super::support::{
    TEST_CUSTOM_PROFILE_ID, TEST_MODEL, TEST_PROFILE_NAME, anthropic_profile_input, gated_text_sse,
    sse_redacted_then_tool_use, temp_dir,
};

const VALID_1X1_PNG_B64: &str = "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR42mNk+M9QDwADhgGAWjR9awAAAABJRU5ErkJggg==";

fn sample_png_input(_name: &str) -> ImageAttachmentInput {
    ImageAttachmentInput::Inline {
        media_type: "image/png".to_owned(),
        base64_data: VALID_1X1_PNG_B64.to_owned(),
    }
}

#[tokio::test]
async fn atomic_pure_image_turn_emits_persisted_supports_rewind_and_uses_default_title() {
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

    // 纯图片首轮发送：允许 content 为空，标题统一兜底 "图片消息"，StartRunAck 返回轻量内容寻址元数据
    let (sink, cap) = capture_channel(Some(Arc::clone(&runtime)));
    let ack = runtime
        .send_message(
            SendMessageInput {
                session_id: None,
                content: "   ".into(),
                workspace_root: None,
                approval_mode: None,
                attachments: vec![sample_png_input("dir/bug [1]|v2.png")],
                ..Default::default()
            },
            sink,
        )
        .await
        .expect("纯图发送应成功");
    assert_eq!(ack.attachments.len(), 1);
    assert_eq!(ack.attachments[0].sha256.len(), 64);
    assert_eq!(ack.attachments[0].media_type, "image/png");
    assert_eq!(
        (ack.attachments[0].width, ack.attachments[0].height),
        (1, 1)
    );
    assert!(ack.attachments[0].byte_size > 0);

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

    // Provider 收到交错文本锚点 + Base64 图片 + 首轮运行时上下文（不含空 Text 块）
    {
        let reqs = recorded.lock().unwrap();
        assert_eq!(reqs.len(), 1);
        let body0: Value = serde_json::from_str(&reqs[0].body).unwrap();
        let user_content = body0["messages"][0]["content"].as_array().unwrap();
        assert_eq!(user_content.len(), 3);
        assert_eq!(user_content[0]["text"], "[Image 1]");
        assert_eq!(user_content[1]["type"], "image");
        assert!(
            user_content[2]["text"]
                .as_str()
                .is_some_and(|t| t.contains("<runtime_context>"))
        );
    }

    let detail = runtime
        .get_session_detail(SessionIdInput {
            session_id: ack.session_id.clone(),
        })
        .await
        .unwrap();
    assert_eq!(detail.session.title, "图片消息");
    assert_eq!(detail.messages[0].content, "");
    assert_eq!(detail.messages[0].attachments.len(), 1);
    assert_eq!(detail.messages[0].attachments[0], ack.attachments[0]);

    // 实体 blob 可按 sha256 直接读取
    assert!(
        storage
            .load_attachment_blob(&ack.attachments[0].sha256)
            .await
            .unwrap()
            .is_some()
    );

    // 当场 rewind_session 可用且同步回收附件与 blob
    let rewind = runtime
        .rewind_session(RewindSessionInput {
            session_id: ack.session_id.clone(),
            message_id: detail.messages[0].id.clone(),
        })
        .await
        .unwrap();
    assert!(rewind.detail.messages.is_empty());
    assert_eq!(
        storage
            .load_attachment_blob(&ack.attachments[0].sha256)
            .await
            .unwrap(),
        None
    );
}

fn catalog_vision_model() -> String {
    agent_runtime::embedded_catalog()
        .catalog()
        .canonical
        .iter()
        .find(|(_, spec)| spec.supports_vision == Some(true))
        .map(|(id, _)| id.clone())
        .expect("内嵌目录必须存在支持视觉的模型")
}

fn catalog_text_only_model() -> String {
    agent_runtime::embedded_catalog()
        .catalog()
        .canonical
        .iter()
        .find(|(_, spec)| spec.supports_vision == Some(false))
        .map(|(id, _)| id.clone())
        .expect("内嵌目录必须存在不支持视觉的纯文本模型")
}

async fn setup_vision_profile(runtime: &ChatRuntime, base_url: &str) {
    let vision_model = catalog_vision_model();
    let text_only_model = catalog_text_only_model();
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
        custom_models: vec![vision_model, text_only_model],
        api_key: Some(SecretString::new("sk-ant-valid-002")),
        clear_api_key: false,
        model_overrides: Default::default(),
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
            model: catalog_text_only_model(),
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
async fn multi_turn_per_message_image_numbering_resets_and_preserves_prefix_after_compaction() {
    let tmp = temp_dir("img-per-msg");
    let storage = Arc::new(InMemoryStorage::new());
    let driver = Arc::new(MemoryDriver::default());
    let creds = Arc::new(TestCredentialStore::with_driver("img-per-msg", driver));
    let (base_url, recorded) = spawn_http_server(vec![
        MockReply::sse(anthropic_sse_text("第1轮看2张图完成")),
        MockReply::sse(anthropic_sse_text("第2轮看第3张图完成")),
        MockReply::sse(anthropic_sse_text("第3轮非视觉自由文本追问完成")),
        // 第4次调用：compact_session 摘要生成
        MockReply::sse(anthropic_sse_text(
            "## 当前目标与约束\n排查 [Image 1]\n## 已完成进展与关键决策\n无\n## 涉及文件与变更\n无\n## 未解决问题与下一步\n无\n## 用户指定保留重点\n无",
        )),
        // 第5次调用：压缩后非视觉纯文本追问
        MockReply::sse(anthropic_sse_text("压缩与清理后继续追问完成")),
    ])
    .await;

    let runtime = Arc::new(
        ChatRuntime::with_components(tmp.config_dir(), creds, no_proxy_client())
            .unwrap()
            .with_storage(Arc::clone(&storage) as Arc<dyn Storage>),
    );
    setup_vision_profile(&runtime, &base_url).await;

    // 1) 第 1 轮上传 2 张图（seq_no = 1, 2）
    let (s1, c1) = capture_channel(None);
    let ack1 = runtime
        .send_message(
            SendMessageInput {
                session_id: None,
                content: "对比这两张".into(),
                attachments: vec![sample_png_input("err1.png"), sample_png_input("err2.png")],
                ..Default::default()
            },
            s1,
        )
        .await
        .unwrap();
    c1.wait_finished().await;
    let sid = ack1.session_id.clone();

    // 2) 第 2 轮上传 1 张图，水化必须重新从 [Image 1] 编号
    let (s2, c2) = capture_channel(None);
    let ack2 = runtime
        .send_message(
            SendMessageInput {
                session_id: Some(sid.clone()),
                content: "再看这一张".into(),
                attachments: vec![sample_png_input("err3.png")],
                ..Default::default()
            },
            s2,
        )
        .await
        .unwrap();
    let detail_after_2 = runtime
        .get_session_detail(SessionIdInput {
            session_id: sid.clone(),
        })
        .await
        .unwrap();
    assert_eq!(detail_after_2.messages[0].attachments.len(), 2);
    assert_eq!(detail_after_2.messages[2].attachments.len(), 1);
    assert_eq!(
        ack2.attachments[0].sha256,
        detail_after_2.messages[2].attachments[0].sha256
    );
    assert!(
        storage
            .load_attachment_blob(&ack2.attachments[0].sha256)
            .await
            .unwrap()
            .is_some()
    );
    c2.wait_finished().await;

    // 3) 切换非视觉模型发送含 `#1` 的纯文本追问：不阻断、不回注，活跃历史图按单条消息 1-based 降级
    runtime
        .set_active_model(agent_runtime::SetActiveModelInput {
            profile_id: TEST_CUSTOM_PROFILE_ID.into(),
            model: catalog_text_only_model(),
        })
        .await
        .unwrap();
    send_text_turn(&runtime, &sid, "修复 PR #1 的样式").await;

    {
        let reqs = recorded.lock().unwrap();
        let body1: Value = serde_json::from_str(&reqs[0].body).unwrap();
        let body2: Value = serde_json::from_str(&reqs[1].body).unwrap();
        let body3: Value = serde_json::from_str(&reqs[2].body).unwrap();

        let msg1_in_1 = &body1["messages"][0];
        let msg1_in_2 = &body2["messages"][0];
        assert_eq!(msg1_in_1, msg1_in_2, "跨轮历史用户图消息必须保持前缀一致");
        assert_eq!(msg1_in_2["content"][0]["text"], "[Image 1]");
        assert_eq!(msg1_in_2["content"][2]["text"], "[Image 2]");

        let msg2_in_2 = &body2["messages"][2];
        assert_eq!(
            msg2_in_2["content"][0]["text"], "[Image 1]",
            "第 2 轮新消息即使全局 seq_no=3 也必须重新从 [Image 1] 编号"
        );
        assert!(!reqs[1].body.contains("[Image #"));
        assert!(!reqs[1].body.contains("err3.png"));

        assert_eq!(
            body3["messages"][0]["content"][0]["text"],
            "[Image 1 omitted: active model does not support vision]"
        );
        assert_eq!(
            body3["messages"][0]["content"][1]["text"],
            "[Image 2 omitted: active model does not support vision]"
        );
        assert_eq!(
            body3["messages"][2]["content"][0]["text"],
            "[Image 1 omitted: active model does not support vision]"
        );
    }

    // 4) 压缩 + LRU 清理后继续在非视觉模型发送纯文本
    runtime
        .compact_session(CompactSessionInput {
            session_id: sid.clone(),
            focus: None,
        })
        .await
        .unwrap();
    storage.cleanup_attachments(0, &[]).await.unwrap();
    send_text_turn(&runtime, &sid, "压缩清理后继续追问").await;
    assert!(
        recorded
            .lock()
            .unwrap()
            .last()
            .unwrap()
            .body
            .contains("压缩清理后继续追问")
    );
}

#[tokio::test]
async fn lru_cleaned_attachment_preserves_history_projection() {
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
    let _ack2 = runtime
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

    // 通过 LRU 直接删除 session_attachments 引用行与 blob，模拟历史附件已被空间配额清理
    let report = storage.cleanup_attachments(0, &[]).await.unwrap();
    assert_eq!(report.deleted_attachments, 1);
    assert!(
        storage
            .load_attachment_blob(&ack1.attachments[0].sha256)
            .await
            .unwrap()
            .is_none()
    );

    let detail = runtime
        .get_session_detail(SessionIdInput {
            session_id: ack1.session_id.clone(),
        })
        .await
        .unwrap();
    assert_eq!(detail.messages[0].attachments.len(), 1);
    assert_eq!(detail.messages[0].attachments[0], ack1.attachments[0]);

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
            "## 当前目标与约束\n保留 [Image 1]\n## 已完成进展与关键决策\n无\n## 涉及文件与变更\n无\n## 未解决问题与下一步\n无\n## 用户指定保留重点\n无",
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
                attachments: vec![ImageAttachmentInput::Inline {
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
    assert_eq!(ack2.attachments.len(), 1);
    assert_eq!(ack2.attachments[0].sha256.len(), 64);
    assert!(
        storage
            .load_attachment_blob(&ack2.attachments[0].sha256)
            .await
            .unwrap()
            .is_some()
    );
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
    // 恢复后的重放请求仍包含已水化的局部 1-based 图片锚点且不发未水化 ImageRef
    let body3: Value = serde_json::from_str(&reqs[3].body).unwrap();
    let user_blocks = body3["messages"].as_array().unwrap().last().unwrap()["content"]
        .as_array()
        .unwrap();
    assert!(
        user_blocks.iter().any(|b| b["text"] == "[Image 1]"),
        "重放请求应包含局部 1-based 图片锚点 [Image 1]，实际: {user_blocks:?}"
    );
    assert!(
        user_blocks.iter().any(|b| b["type"] == "image"),
        "重放请求应包含水化后的 Base64 图片块，实际: {user_blocks:?}"
    );
    assert!(!reqs[3].body.contains("[Image #"));
    assert!(!reqs[3].body.contains("second.png"));
    assert!(reqs[2].body.contains("[Image 1]"));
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
    assert_eq!(detail.messages[0].attachments[0], ack.attachments[0]);
    assert_eq!(detail.messages[1].role, ChatMessageRoleDto::Assistant);
    assert_eq!(
        detail.messages[1].status,
        Some(RunFinishedOutcomeDto::Cancelled)
    );
    assert!(detail.messages[1].attachments.is_empty());
    assert!(
        storage
            .load_attachment_blob(&ack.attachments[0].sha256)
            .await
            .unwrap()
            .is_some()
    );

    let rewind = runtime
        .rewind_session(RewindSessionInput {
            session_id: ack.session_id.clone(),
            message_id: detail.messages[0].id.clone(),
        })
        .await
        .unwrap();
    assert!(rewind.detail.messages.is_empty());
    assert_eq!(
        storage
            .load_attachment_blob(&ack.attachments[0].sha256)
            .await
            .unwrap(),
        None
    );
}

#[tokio::test]
async fn read_tool_local_file_hydrates_for_model_without_persisting_base64_or_leaking_host_path() {
    use super::support::sse_redacted_then_tool_use;

    let tmp = temp_dir("read-local-img");
    let ws = tmp.workspace("repo");
    std::fs::write(
        ws.join("sample.png"),
        decode_base64_strict(VALID_1X1_PNG_B64).unwrap(),
    )
    .unwrap();

    let storage = Arc::new(InMemoryStorage::new());
    let driver = Arc::new(MemoryDriver::default());
    let creds = Arc::new(TestCredentialStore::with_driver("read-local-img", driver));
    let (base_url, recorded) = spawn_http_server(vec![
        MockReply::sse(sse_redacted_then_tool_use(
            "tu_read_png",
            "read",
            &serde_json::json!({ "path": "sample.png" }),
        )),
        MockReply::sse(anthropic_sse_text("工作区图片分析完毕")),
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
            Some(SecretString::new("sk-ant-read-local-img")),
            false,
        ))
        .await
        .unwrap();

    let (ch, cap) = capture_channel(Some(Arc::clone(&runtime)));
    let ack = runtime
        .send_message(
            SendMessageInput {
                session_id: None,
                content: "读一下 sample.png".into(),
                workspace_root: Some(ws.to_string_lossy().into_owned()),
                approval_mode: Some(ApprovalMode::FullAuto),
                ..Default::default()
            },
            ch,
        )
        .await
        .unwrap();
    let envs = cap.wait_finished().await;
    assert!(matches!(
        envs.last().unwrap().event,
        ChatStreamEvent::RunFinished {
            outcome: RunFinishedOutcomeDto::Completed,
            ..
        }
    ));

    // 1. Live 事件 DTO 仅传回 sha256 外部化元信息，绝不携带 Base64 与宿主机绝对路径
    let finished_output = envs
        .iter()
        .find_map(|e| match &e.event {
            ChatStreamEvent::ToolCallFinished { output, .. } => Some(output.clone()),
            _ => None,
        })
        .expect("应发射 ToolCallFinished");
    let finished_json = serde_json::to_string(&finished_output).unwrap();
    assert!(!finished_json.contains(VALID_1X1_PNG_B64));
    assert!(!finished_json.contains(&ws.to_string_lossy().replace('\\', "/")));
    assert!(matches!(
        finished_output.content.get(1),
        Some(ToolResultContentDto::ImageRef {
            image_ref: ToolImageRefDto {
                sha256,
                media_type,
                width: 1,
                height: 1,
                ..
            }
        }) if sha256.len() == 64 && media_type == "image/png"
    ));

    // 2. 存储消息与 Trace 零 Base64；模型第 2 步请求收到由 ImageHydrationHook 水化后的 Base64 图片
    let msgs = storage.load_messages(&ack.session_id).await.unwrap();
    assert!(
        msgs.iter()
            .all(|m| !message_contains_inline_base64(&m.message))
    );
    let traces = storage.load_traces(&ack.session_id).await.unwrap();
    assert!(
        traces
            .iter()
            .flat_map(|t| &t.tool_calls)
            .all(|tc| !tool_output_contains_inline_base64(&tc.output))
    );

    let reqs = recorded.lock().unwrap();
    assert_eq!(reqs.len(), 2);
    assert!(
        reqs[1].body.contains(VALID_1X1_PNG_B64),
        "模型第 2 步请求必须收到水化后的工具图片 Base64"
    );
}

#[tokio::test]
async fn supports_vision_none_allows_images_and_400_rejection_fails_without_retry() {
    let tmp = temp_dir("img-no-fallback-400");
    let storage = Arc::new(InMemoryStorage::new());
    let driver = Arc::new(MemoryDriver::default());
    let creds = Arc::new(TestCredentialStore::with_driver("img-no-fallback", driver));
    let (base_url, recorded) = spawn_http_server(vec![
        MockReply::sse(anthropic_sse_text("未知目录模型直传成功")),
        MockReply::Error {
            status: 400,
            body: r#"{"type":"error","error":{"type":"invalid_request_error","message":"Model custom-text-only-outside-catalog does not support image inputs"}}"#.into(),
        },
    ])
    .await;

    let runtime = Arc::new(
        ChatRuntime::with_components(tmp.config_dir(), creds, no_proxy_client())
            .unwrap()
            .with_storage(Arc::clone(&storage) as Arc<dyn Storage>),
    );
    // 目录外自定义模型（supports_vision == None）
    runtime
        .save_provider_profile(anthropic_profile_input(
            "custom-text-only-outside-catalog",
            base_url,
            AuthModeDto::ApiKey,
            Some(SecretString::new("sk-ant-valid-fallback")),
            false,
        ))
        .await
        .unwrap();

    // 1) 上游接受图片时正常直传并完成
    let (sink_ok, cap_ok) = capture_channel(Some(Arc::clone(&runtime)));
    let ack_ok = runtime
        .send_message(
            SendMessageInput {
                session_id: None,
                content: "帮我看下这张截图".into(),
                attachments: vec![sample_png_input("diag-ok.png")],
                ..Default::default()
            },
            sink_ok,
        )
        .await
        .expect("supports_vision == None 不应在提交前拦截图片");
    assert_eq!(ack_ok.attachments.len(), 1);
    let events_ok = cap_ok.wait_finished().await;
    assert!(matches!(
        &events_ok.last().unwrap().event,
        ChatStreamEvent::RunFinished {
            outcome: RunFinishedOutcomeDto::Completed,
            ..
        }
    ));

    // 2) 上游返回 400 图片拒收时直接失败，不做同一步降级重试
    let (sink_err, cap_err) = capture_channel(Some(Arc::clone(&runtime)));
    runtime
        .send_message(
            SendMessageInput {
                session_id: None,
                content: "再来一张截图".into(),
                attachments: vec![sample_png_input("diag-err.png")],
                ..Default::default()
            },
            sink_err,
        )
        .await
        .unwrap();
    let events_err = cap_err.wait_finished().await;
    assert!(matches!(
        &events_err.last().unwrap().event,
        ChatStreamEvent::RunFinished {
            outcome: RunFinishedOutcomeDto::Failed,
            ..
        }
    ));

    let reqs = recorded.lock().unwrap();
    assert_eq!(reqs.len(), 2, "两轮各仅发起 1 次 HTTP 请求，绝无降级重试");
    assert!(reqs[0].body.contains(VALID_1X1_PNG_B64));
    assert!(reqs[1].body.contains(VALID_1X1_PNG_B64));
}

fn build_noisy_compliant_png_b64(width: u32, height: u32, seed_init: u64) -> String {
    let mut seed = seed_init;
    let mut img = ImageBuffer::<Rgb<u8>, Vec<u8>>::new(width, height);
    for pixel in img.pixels_mut() {
        seed = seed.wrapping_mul(6364136223846793005).wrapping_add(1);
        let r = (seed >> 56) as u8;
        let g = (seed >> 48) as u8;
        let b = (seed >> 40) as u8;
        *pixel = Rgb([r, g, b]);
    }
    let mut bytes = Vec::new();
    DynamicImage::ImageRgb8(img)
        .write_to(&mut Cursor::new(&mut bytes), ImageFormat::Png)
        .expect("生成测试 PNG 失败");
    BASE64_STANDARD.encode(&bytes)
}

struct CountingAttachmentStorage {
    inner: Arc<InMemoryStorage>,
    load_blob_calls: AtomicUsize,
}

impl Storage for CountingAttachmentStorage {
    fn create_session<'a>(
        &'a self,
        session: SessionRecord,
    ) -> agent_core::BoxFuture<'a, Result<(), agent_core::CoreError>> {
        self.inner.create_session(session)
    }
    fn get_session<'a>(
        &'a self,
        session_id: &'a str,
    ) -> agent_core::BoxFuture<'a, Result<Option<SessionRecord>, agent_core::CoreError>> {
        self.inner.get_session(session_id)
    }
    fn list_sessions(
        &self,
    ) -> agent_core::BoxFuture<'_, Result<Vec<SessionRecord>, agent_core::CoreError>> {
        self.inner.list_sessions()
    }
    fn rename_session<'a>(
        &'a self,
        session_id: &'a str,
        title: &'a str,
    ) -> agent_core::BoxFuture<'a, Result<Option<SessionRecord>, agent_core::CoreError>> {
        self.inner.rename_session(session_id, title)
    }
    fn update_session_workspace<'a>(
        &'a self,
        session_id: &'a str,
        workspace_root: Option<&'a str>,
    ) -> agent_core::BoxFuture<'a, Result<Option<SessionRecord>, agent_core::CoreError>> {
        self.inner
            .update_session_workspace(session_id, workspace_root)
    }
    fn update_session_approval_mode<'a>(
        &'a self,
        session_id: &'a str,
        approval_mode: ApprovalMode,
    ) -> agent_core::BoxFuture<'a, Result<Option<SessionRecord>, agent_core::CoreError>> {
        self.inner
            .update_session_approval_mode(session_id, approval_mode)
    }
    fn update_session_preset<'a>(
        &'a self,
        session_id: &'a str,
        preset_id: Option<&'a str>,
    ) -> agent_core::BoxFuture<'a, Result<Option<SessionRecord>, agent_core::CoreError>> {
        self.inner.update_session_preset(session_id, preset_id)
    }
    fn delete_session<'a>(
        &'a self,
        session_id: &'a str,
    ) -> agent_core::BoxFuture<'a, Result<bool, agent_core::CoreError>> {
        self.inner.delete_session(session_id)
    }
    fn append_messages<'a>(
        &'a self,
        session_id: &'a str,
        messages: &'a [StoredMessage],
    ) -> agent_core::BoxFuture<'a, Result<(), agent_core::CoreError>> {
        self.inner.append_messages(session_id, messages)
    }
    fn load_messages<'a>(
        &'a self,
        session_id: &'a str,
    ) -> agent_core::BoxFuture<'a, Result<Vec<StoredMessage>, agent_core::CoreError>> {
        self.inner.load_messages(session_id)
    }
    fn append_traces<'a>(
        &'a self,
        session_id: &'a str,
        entries: &'a [TraceEntry],
    ) -> agent_core::BoxFuture<'a, Result<(), agent_core::CoreError>> {
        self.inner.append_traces(session_id, entries)
    }
    fn load_traces<'a>(
        &'a self,
        session_id: &'a str,
    ) -> agent_core::BoxFuture<'a, Result<Vec<TraceEntry>, agent_core::CoreError>> {
        self.inner.load_traces(session_id)
    }
    fn record_turn_outcome<'a>(
        &'a self,
        record: &'a TurnOutcomeRecord,
    ) -> agent_core::BoxFuture<'a, Result<(), agent_core::CoreError>> {
        self.inner.record_turn_outcome(record)
    }
    fn load_turn_outcomes<'a>(
        &'a self,
        session_id: &'a str,
    ) -> agent_core::BoxFuture<'a, Result<Vec<TurnOutcomeRecord>, agent_core::CoreError>> {
        self.inner.load_turn_outcomes(session_id)
    }
    fn append_file_snapshots<'a>(
        &'a self,
        session_id: &'a str,
        snapshots: &'a [FileSnapshotRecord],
    ) -> agent_core::BoxFuture<'a, Result<(), agent_core::CoreError>> {
        self.inner.append_file_snapshots(session_id, snapshots)
    }
    fn load_file_snapshots_from<'a>(
        &'a self,
        session_id: &'a str,
        from_turn_seq: u64,
    ) -> agent_core::BoxFuture<'a, Result<Vec<FileSnapshotRecord>, agent_core::CoreError>> {
        self.inner
            .load_file_snapshots_from(session_id, from_turn_seq)
    }
    fn append_compaction<'a>(
        &'a self,
        record: &'a CompactionRecord,
    ) -> agent_core::BoxFuture<'a, Result<(), agent_core::CoreError>> {
        self.inner.append_compaction(record)
    }
    fn load_compactions<'a>(
        &'a self,
        session_id: &'a str,
    ) -> agent_core::BoxFuture<'a, Result<Vec<CompactionRecord>, agent_core::CoreError>> {
        self.inner.load_compactions(session_id)
    }
    fn rewind_session_to<'a>(
        &'a self,
        session_id: &'a str,
        from_seq: u64,
        from_turn_seq: u64,
    ) -> agent_core::BoxFuture<'a, Result<SessionRecord, agent_core::CoreError>> {
        self.inner
            .rewind_session_to(session_id, from_seq, from_turn_seq)
    }
    fn stage_attachment_blob<'a>(
        &'a self,
        attachment: NewAttachment,
        staged_at_ms: i64,
    ) -> agent_core::BoxFuture<'a, Result<SessionAttachmentRecord, agent_core::CoreError>> {
        self.inner.stage_attachment_blob(attachment, staged_at_ms)
    }
    fn persist_user_message_with_attachments<'a>(
        &'a self,
        session_id: &'a str,
        attachments: Vec<UserAttachmentInput>,
        created_at_ms: i64,
        build_message: AttachmentMessageBuilder,
    ) -> agent_core::BoxFuture<
        'a,
        Result<(StoredMessage, Vec<SessionAttachmentRecord>), agent_core::CoreError>,
    > {
        self.inner.persist_user_message_with_attachments(
            session_id,
            attachments,
            created_at_ms,
            build_message,
        )
    }
    fn persist_tool_attachment<'a>(
        &'a self,
        session_id: &'a str,
        message_seq: u64,
        attachment: NewAttachment,
        created_at_ms: i64,
    ) -> agent_core::BoxFuture<'a, Result<SessionAttachmentRecord, agent_core::CoreError>> {
        self.inner
            .persist_tool_attachment(session_id, message_seq, attachment, created_at_ms)
    }
    fn load_attachment_blob<'a>(
        &'a self,
        sha256: &'a str,
    ) -> agent_core::BoxFuture<'a, Result<Option<AttachmentBlob>, agent_core::CoreError>> {
        self.load_blob_calls.fetch_add(1, Ordering::SeqCst);
        self.inner.load_attachment_blob(sha256)
    }
    fn cleanup_attachments<'a>(
        &'a self,
        max_total_bytes: u64,
        running_session_ids: &'a [String],
    ) -> agent_core::BoxFuture<'a, Result<AttachmentCleanupReport, agent_core::CoreError>> {
        self.inner
            .cleanup_attachments(max_total_bytes, running_session_ids)
    }
}

#[tokio::test]
async fn new_session_preflight_budget_overflow_rejects_synchronously_without_empty_session() {
    let tmp = temp_dir("img-preflight-new-session");
    let storage = Arc::new(InMemoryStorage::new());
    let driver = Arc::new(MemoryDriver::default());
    let creds = Arc::new(TestCredentialStore::with_driver(
        "img-preflight-new",
        driver,
    ));
    let (base_url, recorded) = spawn_http_server(Vec::new()).await;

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
            Some(SecretString::new("sk-ant-valid-preflight-new")),
            false,
        ))
        .await
        .unwrap();

    // 单条消息 5 张 <= 单条上限 10 张，单图 ~4.5MB <= 5MB；但 5 张总出站编码 ~22.5MB > Custom+AnthropicMessages 20MB 上限，
    // 须在 preflight 阶段同步拒收且绝不在库内创建空会话
    let large_b64 = build_noisy_compliant_png_b64(1100, 1050, 0x0bad_c0de_1234_5678);
    assert!(
        large_b64.len() > 4_000_000 && large_b64.len() < 5_000_000,
        "构造的大合规 PNG Base64 应在 4MB..5MB，实际 {}",
        large_b64.len()
    );
    let over_total_bytes_inputs: Vec<ImageAttachmentInput> = (0..5)
        .map(|_| ImageAttachmentInput::Inline {
            media_type: "image/png".into(),
            base64_data: large_b64.clone(),
        })
        .collect();
    let (sink, _cap) = capture_channel(Some(Arc::clone(&runtime)));
    let err = runtime
        .send_message(
            SendMessageInput {
                session_id: None,
                content: "新建会话出站总字节超限".into(),
                attachments: over_total_bytes_inputs,
                ..Default::default()
            },
            sink,
        )
        .await
        .expect_err("新建会话整请求总字节超限必须同步返回 Err");
    assert_eq!(err.code, IpcErrorCode::InvalidInput);
    assert!(
        storage.list_sessions().await.unwrap().is_empty(),
        "新建会话同步拒收后库内不得残留空会话"
    );
    assert!(
        recorded.lock().unwrap().is_empty(),
        "同步拒收不得发起任何上游 HTTP 请求"
    );
}

#[tokio::test]
async fn existing_session_near_limit_images_reject_synchronously_without_appending_messages() {
    let tmp = temp_dir("img-preflight-existing");
    let storage = Arc::new(InMemoryStorage::new());
    let driver = Arc::new(MemoryDriver::default());
    let creds = Arc::new(TestCredentialStore::with_driver(
        "img-preflight-exist",
        driver,
    ));
    let (base_url, recorded) = spawn_http_server(vec![
        MockReply::sse(anthropic_sse_text("历史图10张已记录")),
        MockReply::sse(anthropic_sse_text("历史图19张已记录")),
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
            Some(SecretString::new("sk-ant-valid-preflight-exist")),
            false,
        ))
        .await
        .unwrap();

    // 1) 分两轮写入 19 张历史图（受单条 10 张限制：10 + 9），续发 2 张 => 合计 21 > 20 同步拒收
    let seed_10: Vec<ImageAttachmentInput> = (0..10)
        .map(|i| sample_png_input(&format!("seed-a-{i}.png")))
        .collect();
    let (sink1a, cap1a) = capture_channel(Some(Arc::clone(&runtime)));
    let ack1 = runtime
        .send_message(
            SendMessageInput {
                session_id: None,
                content: "写入前10张历史图".into(),
                attachments: seed_10,
                ..Default::default()
            },
            sink1a,
        )
        .await
        .unwrap();
    let _ = cap1a.wait_finished().await;

    let seed_9: Vec<ImageAttachmentInput> = (0..9)
        .map(|i| sample_png_input(&format!("seed-b-{i}.png")))
        .collect();
    let (sink1b, cap1b) = capture_channel(Some(Arc::clone(&runtime)));
    runtime
        .send_message(
            SendMessageInput {
                session_id: Some(ack1.session_id.clone()),
                content: "补齐到19张历史图".into(),
                attachments: seed_9,
                ..Default::default()
            },
            sink1b,
        )
        .await
        .unwrap();
    let _ = cap1b.wait_finished().await;

    let msg_count_before = storage.load_messages(&ack1.session_id).await.unwrap().len();
    let att_count_before: usize = runtime
        .get_session_detail(SessionIdInput {
            session_id: ack1.session_id.clone(),
        })
        .await
        .unwrap()
        .messages
        .iter()
        .map(|m| m.attachments.len())
        .sum();
    assert_eq!(att_count_before, 19);

    let (sink_rej_cnt, _cap_rej_cnt) = capture_channel(Some(Arc::clone(&runtime)));
    let err_cnt = runtime
        .send_message(
            SendMessageInput {
                session_id: Some(ack1.session_id.clone()),
                content: "再发2张超20张".into(),
                attachments: vec![
                    sample_png_input("extra-1.png"),
                    sample_png_input("extra-2.png"),
                ],
                ..Default::default()
            },
            sink_rej_cnt,
        )
        .await
        .expect_err("历史19张再发2张必须同步返回 Err");
    assert_eq!(err_cnt.code, IpcErrorCode::InvalidInput);
    assert_eq!(
        storage.load_messages(&ack1.session_id).await.unwrap().len(),
        msg_count_before,
        "张数超限拒收不得追加新消息"
    );
    let att_count_after: usize = runtime
        .get_session_detail(SessionIdInput {
            session_id: ack1.session_id.clone(),
        })
        .await
        .unwrap()
        .messages
        .iter()
        .map(|m| m.attachments.len())
        .sum();
    assert_eq!(
        att_count_after, att_count_before,
        "张数超限拒收不得持久化附件"
    );
    assert_eq!(recorded.lock().unwrap().len(), 2);

    // 2) 历史出站字节近上限：4 张约 4.5MB Base64 的合规 PNG（共约 18MB <= 20MB），再发 1 张使总出站 Base64 超 20MB
    let large_b64 = build_noisy_compliant_png_b64(1100, 1050, 0x1234_5678_9abc_def0);
    assert!(
        large_b64.len() > 4_000_000 && large_b64.len() < 5_000_000,
        "构造的大合规 PNG Base64 应在 4MB..5MB，实际 {}",
        large_b64.len()
    );
    let big_4: Vec<ImageAttachmentInput> = (0..4)
        .map(|_| ImageAttachmentInput::Inline {
            media_type: "image/png".into(),
            base64_data: large_b64.clone(),
        })
        .collect();
    // 新建一个干净会话验证总出站字节近上限（复用新 mock 返回）
    let (base_url2, recorded2) =
        spawn_http_server(vec![MockReply::sse(anthropic_sse_text("大历史图已记录"))]).await;
    let mut cfg = anthropic_profile_input(
        TEST_MODEL,
        base_url2,
        AuthModeDto::ApiKey,
        Some(SecretString::new("sk-ant-valid-preflight-bytes")),
        false,
    );
    cfg.id = "anthropic-bytes".into();
    runtime.save_provider_profile(cfg).await.unwrap();
    runtime
        .set_active_model(SetActiveModelInput {
            profile_id: "anthropic-bytes".into(),
            model: TEST_MODEL.into(),
        })
        .await
        .unwrap();

    let (sink_big1, cap_big1) = capture_channel(Some(Arc::clone(&runtime)));
    let ack_big1 = runtime
        .send_message(
            SendMessageInput {
                session_id: None,
                content: "写入4张大图".into(),
                attachments: big_4,
                ..Default::default()
            },
            sink_big1,
        )
        .await
        .unwrap();
    let seeded_msgs_session = ack_big1.session_id.clone();
    let _ = cap_big1.wait_finished().await;
    let bytes_msg_before = storage
        .load_messages(&seeded_msgs_session)
        .await
        .unwrap()
        .len();

    let (sink_rej_bytes, _cap_rej_bytes) = capture_channel(Some(Arc::clone(&runtime)));
    let err_bytes = runtime
        .send_message(
            SendMessageInput {
                session_id: Some(seeded_msgs_session.clone()),
                content: "再发第5张大图超总字节".into(),
                attachments: vec![ImageAttachmentInput::Inline {
                    media_type: "image/png".into(),
                    base64_data: large_b64,
                }],
                ..Default::default()
            },
            sink_rej_bytes,
        )
        .await
        .expect_err("总出站编码字节超 20MB 必须同步返回 Err");
    assert_eq!(err_bytes.code, IpcErrorCode::InvalidInput);
    assert_eq!(
        storage
            .load_messages(&seeded_msgs_session)
            .await
            .unwrap()
            .len(),
        bytes_msg_before,
        "总字节超限拒收不得追加新消息"
    );
    assert_eq!(recorded2.lock().unwrap().len(), 1);
}

#[tokio::test]
async fn step0_handover_avoids_reread_and_step1_rereads_and_rejects_tool_image_overflow() {
    use super::support::sse_redacted_then_tool_use;

    let tmp = temp_dir("img-handover-e2e");
    let ws = tmp.workspace("repo");
    std::fs::write(
        ws.join("tool_sample.png"),
        decode_base64_strict(VALID_1X1_PNG_B64).unwrap(),
    )
    .unwrap();

    let inner_storage = Arc::new(InMemoryStorage::new());
    let counting = Arc::new(CountingAttachmentStorage {
        inner: Arc::clone(&inner_storage),
        load_blob_calls: AtomicUsize::new(0),
    });
    let driver = Arc::new(MemoryDriver::default());
    let creds = Arc::new(TestCredentialStore::with_driver("img-handover-e2e", driver));
    let (base_url, recorded) = spawn_http_server(vec![
        // Turn 1 (step 0 only): 1 new image -> step 0 命中一次性移交，0 次 load_attachment_blob
        MockReply::sse(anthropic_sse_text("第1轮完成")),
        // Turn 2 (step 0 + read tool -> step 1): 验证 step 0 不重读且 step >= 1 槽位已空重新读库
        MockReply::sse(sse_redacted_then_tool_use(
            "tu_read_1",
            "read",
            &serde_json::json!({ "path": "tool_sample.png" }),
        )),
        MockReply::sse(anthropic_sse_text("第2轮工具图分析完成")),
        // Turn 3: 补齐 10 张图
        MockReply::sse(anthropic_sse_text("第3轮补齐10张完成")),
        // Turn 4 (step 0 + read tool -> step 1 超 20 张上限): step 1 显式拒绝而非静默淘汰
        MockReply::sse(sse_redacted_then_tool_use(
            "tu_read_2",
            "read",
            &serde_json::json!({ "path": "tool_sample.png" }),
        )),
        // 哨兵回复：若 step 1 未拦截则会真实打到上游并消费本回复而使测试失败
        MockReply::sse(anthropic_sse_text("SENTINEL_MUST_NOT_BE_REACHED")),
    ])
    .await;

    let runtime = Arc::new(
        ChatRuntime::with_components(tmp.config_dir(), creds, no_proxy_client())
            .unwrap()
            .with_storage(Arc::clone(&counting) as Arc<dyn Storage>),
    );
    runtime
        .save_provider_profile(anthropic_profile_input(
            TEST_MODEL,
            base_url,
            AuthModeDto::ApiKey,
            Some(SecretString::new("sk-ant-valid-handover")),
            false,
        ))
        .await
        .unwrap();

    // Turn 1: 新建会话发 1 张图，preflight 直接处理内存字节，step 0 一次性取出 => load_attachment_blob == 0
    let (sink1, cap1) = capture_channel(Some(Arc::clone(&runtime)));
    let ack1 = runtime
        .send_message(
            SendMessageInput {
                session_id: None,
                content: "第1轮图片".into(),
                workspace_root: Some(ws.to_string_lossy().into_owned()),
                attachments: vec![ImageAttachmentInput::Inline {
                    media_type: "image/png".into(),
                    base64_data: build_noisy_compliant_png_b64(4, 4, 1),
                }],
                ..Default::default()
            },
            sink1,
        )
        .await
        .unwrap();
    let ev1 = cap1.wait_finished().await;
    assert!(matches!(
        &ev1.last().unwrap().event,
        ChatStreamEvent::RunFinished {
            outcome: RunFinishedOutcomeDto::Completed,
            ..
        }
    ));
    assert_eq!(
        counting.load_blob_calls.load(Ordering::SeqCst),
        0,
        "Turn 1 step 0 必须复用预检移交副本，不应调用 load_attachment_blob"
    );

    // Turn 2: 再发 1 张不同哈希的图，且触发工具读图进入 step 1
    // preflight 读 1 次历史图 turn1.png (+1)；step 0 命中一次性移交 (+0)；step 1 槽位已空重新读 turn1 + turn2 + tool_sample (+3) => 共 4 次
    counting.load_blob_calls.store(0, Ordering::SeqCst);
    let (sink2, cap2) = capture_channel(Some(Arc::clone(&runtime)));
    runtime
        .send_message(
            SendMessageInput {
                session_id: Some(ack1.session_id.clone()),
                content: "第2轮图片并用read读工作区图".into(),
                attachments: vec![ImageAttachmentInput::Inline {
                    media_type: "image/png".into(),
                    base64_data: build_noisy_compliant_png_b64(4, 4, 2),
                }],
                ..Default::default()
            },
            sink2,
        )
        .await
        .unwrap();
    let ev2 = cap2.wait_finished().await;
    assert!(matches!(
        &ev2.last().unwrap().event,
        ChatStreamEvent::RunFinished {
            outcome: RunFinishedOutcomeDto::Completed,
            ..
        }
    ));
    assert_eq!(
        counting.load_blob_calls.load(Ordering::SeqCst),
        4,
        "preflight(+1)、step 0 一次性移交(+0)、step >= 1 无跨步缓存重读(+3) 合计应为 4 次"
    );

    // Turn 3: 写入 10 张图；因 Turn 2 正常以 Assistant 收尾，其旧工具图在后续轮次会被 micro_prune 折叠，
    // 故活跃用户图累计为 turn1(1) + turn2(1) + pad10(10) = 12 张
    let pad_10: Vec<ImageAttachmentInput> = (0..10)
        .map(|i| sample_png_input(&format!("pad-a-{i}.png")))
        .collect();
    let (sink3, cap3) = capture_channel(Some(Arc::clone(&runtime)));
    runtime
        .send_message(
            SendMessageInput {
                session_id: Some(ack1.session_id.clone()),
                content: "先补10张图".into(),
                attachments: pad_10,
                ..Default::default()
            },
            sink3,
        )
        .await
        .unwrap();
    let _ = cap3.wait_finished().await;

    // Turn 4: 再发 8 张 => preflight 与 step 0 均恰好计 12+8=20 张通过并调用 read 读第 21 张图 => step 1 显式拒收
    let pad_8: Vec<ImageAttachmentInput> = (0..8)
        .map(|i| sample_png_input(&format!("pad-b-{i}.png")))
        .collect();
    let (sink4, cap4) = capture_channel(Some(Arc::clone(&runtime)));
    runtime
        .send_message(
            SendMessageInput {
                session_id: Some(ack1.session_id),
                content: "补足20张再让工具多读第21张".into(),
                attachments: pad_8,
                ..Default::default()
            },
            sink4,
        )
        .await
        .expect("恰好20张应通过 step 0 预检");
    let ev4 = cap4.wait_finished().await;
    match &ev4.last().unwrap().event {
        ChatStreamEvent::RunFinished {
            outcome: RunFinishedOutcomeDto::Failed,
            error: Some(err),
            ..
        } => {
            assert_eq!(
                err.code,
                IpcErrorCode::InvalidInput,
                "step 1 超限必须返回 InvalidInput，实际：{err:?}"
            );
            assert!(
                err.message.contains("21"),
                "step 1 超限错误信息必须说明达到 21 张上限，实际：{}",
                err.message
            );
        }
        other => panic!(
            "step 1 工具返回第 21 张图超出预算必须显式 Failed(InvalidInput)，实际：{other:?}"
        ),
    }
    assert_eq!(
        recorded.lock().unwrap().len(),
        5,
        "Turn1(1) + Turn2(2) + Turn3(1) + Turn4 step0(1)，step 1 在拦截后绝不消费第 6 条哨兵回复"
    );
}

#[tokio::test]
async fn unclosed_trailing_tool_image_after_failure_is_counted_in_next_turn_preflight() {
    use super::support::sse_redacted_then_tool_use;

    let tmp = temp_dir("img-preflight-trailing-tool");
    let ws = tmp.workspace("repo");
    std::fs::write(
        ws.join("tool_sample.png"),
        decode_base64_strict(VALID_1X1_PNG_B64).unwrap(),
    )
    .unwrap();

    let storage = Arc::new(InMemoryStorage::new());
    let driver = Arc::new(MemoryDriver::default());
    let creds = Arc::new(TestCredentialStore::with_driver(
        "img-trailing-tool",
        driver,
    ));
    let (base_url, recorded) = spawn_http_server(vec![
        // Turn 1 (10张) + Turn 2 (9张)
        MockReply::sse(anthropic_sse_text("前10张已存")),
        MockReply::sse(anthropic_sse_text("19张已存")),
        // Turn 3 (step 0 调用 read 产生单轨 sha256 工具图，step 1 上游 400 失败使末尾停留在未闭合 Role::Tool)
        MockReply::sse(sse_redacted_then_tool_use(
            "tu_trailing",
            "read",
            &serde_json::json!({ "path": "tool_sample.png" }),
        )),
        MockReply::Error {
            status: 400,
            body: r#"{"type":"error","error":{"type":"invalid_request_error","message":"downstream aborted"}}"#.into(),
        },
        // 哨兵回复：Turn 4 同步拒收绝不能发起第 5 次 HTTP 请求
        MockReply::sse(anthropic_sse_text("PREFLIGHT_SHOULD_BLOCK")),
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
            Some(SecretString::new("sk-ant-valid-trailing-tool")),
            false,
        ))
        .await
        .unwrap();

    let seed_10: Vec<ImageAttachmentInput> = (0..10)
        .map(|i| sample_png_input(&format!("seed-a-{i}.png")))
        .collect();
    let (s1, c1) = capture_channel(Some(Arc::clone(&runtime)));
    let ack1 = runtime
        .send_message(
            SendMessageInput {
                session_id: None,
                content: "写入10张".into(),
                workspace_root: Some(ws.to_string_lossy().into_owned()),
                attachments: seed_10,
                ..Default::default()
            },
            s1,
        )
        .await
        .unwrap();
    let _ = c1.wait_finished().await;

    let seed_9: Vec<ImageAttachmentInput> = (0..9)
        .map(|i| sample_png_input(&format!("seed-b-{i}.png")))
        .collect();
    let (s2, c2) = capture_channel(Some(Arc::clone(&runtime)));
    runtime
        .send_message(
            SendMessageInput {
                session_id: Some(ack1.session_id.clone()),
                content: "补足19张".into(),
                attachments: seed_9,
                ..Default::default()
            },
            s2,
        )
        .await
        .unwrap();
    let _ = c2.wait_finished().await;

    let (s3, c3) = capture_channel(Some(Arc::clone(&runtime)));
    runtime
        .send_message(
            SendMessageInput {
                session_id: Some(ack1.session_id.clone()),
                content: "读工具图后失败中断".into(),
                ..Default::default()
            },
            s3,
        )
        .await
        .unwrap();
    let ev3 = c3.wait_finished().await;
    assert!(matches!(
        &ev3.last().unwrap().event,
        ChatStreamEvent::RunFinished {
            outcome: RunFinishedOutcomeDto::Failed,
            ..
        }
    ));

    let msg_count_before = storage.load_messages(&ack1.session_id).await.unwrap().len();
    let att_count_before: usize = runtime
        .get_session_detail(SessionIdInput {
            session_id: ack1.session_id.clone(),
        })
        .await
        .unwrap()
        .messages
        .iter()
        .map(|m| m.attachments.len())
        .sum();
    assert_eq!(att_count_before, 19);

    // Turn 4: 历史已有 19 张 User 图 + 1 张尾部未闭合活跃 Role::Tool 图 = 20 张；再发 1 张必须同步拒收且零脏消息
    let (s4, _c4) = capture_channel(Some(Arc::clone(&runtime)));
    let err = runtime
        .send_message(
            SendMessageInput {
                session_id: Some(ack1.session_id.clone()),
                content: "再发1张应触发preflight拒收".into(),
                attachments: vec![sample_png_input("overflow-after-tool.png")],
                ..Default::default()
            },
            s4,
        )
        .await
        .expect_err("尾部未闭合活跃工具图占用名额后，再发新图超限必须由 preflight 同步拒收");
    assert_eq!(err.code, IpcErrorCode::InvalidInput);
    assert!(
        err.message.contains("21"),
        "应明确包含含未闭合工具图在内的 21 张总数提示，实际：{}",
        err.message
    );
    assert_eq!(
        storage.load_messages(&ack1.session_id).await.unwrap().len(),
        msg_count_before,
        "preflight 同步拒收绝不得写入脏用户消息"
    );
    let att_count_after: usize = runtime
        .get_session_detail(SessionIdInput {
            session_id: ack1.session_id.clone(),
        })
        .await
        .unwrap()
        .messages
        .iter()
        .map(|m| m.attachments.len())
        .sum();
    assert_eq!(
        att_count_after, att_count_before,
        "preflight 同步拒收绝不得落盘新附件"
    );
    assert_eq!(
        recorded.lock().unwrap().len(),
        4,
        "Turn 4 同步拒收不得消耗第 5 条哨兵 HTTP 回复"
    );
}

fn build_tall_1080x10000_png_bytes(seed_init: u64) -> Vec<u8> {
    let width = 1080u32;
    let height = 10000u32;
    let mut seed = seed_init;
    let mut img = ImageBuffer::<Rgb<u8>, Vec<u8>>::new(width, height);
    for (x, y, pixel) in img.enumerate_pixels_mut() {
        if y < 2000 {
            let stripe = ((x / 64 + y / 64) % 2) as u8 * 20;
            *pixel = Rgb([220 - stripe, 40 + stripe, 40 + stripe]);
        } else if (3500..4200).contains(&y) {
            seed = seed.wrapping_mul(6364136223846793005).wrapping_add(1);
            *pixel = Rgb([(seed >> 56) as u8, (seed >> 48) as u8, (seed >> 40) as u8]);
        } else if y >= 8000 {
            let stripe = ((x / 64 + y / 64) % 2) as u8 * 20;
            *pixel = Rgb([30 + stripe, 80 + stripe, 230 - stripe]);
        } else {
            let v = ((y - 2000) * 180 / 6000) as u8;
            *pixel = Rgb([60, 120 + (v / 2), 90 + (v / 3)]);
        }
    }
    let mut bytes = Vec::new();
    DynamicImage::ImageRgb8(img)
        .write_to(&mut Cursor::new(&mut bytes), ImageFormat::Png)
        .expect("生成 1080x10000 测试 PNG 失败");
    bytes
}

fn build_large_noisy_png_bytes(
    width: u32,
    height: u32,
    noise_rows: u32,
    seed_init: u64,
) -> Vec<u8> {
    let mut seed = seed_init;
    let mut img = ImageBuffer::<Rgb<u8>, Vec<u8>>::new(width, height);
    for (x, y, pixel) in img.enumerate_pixels_mut() {
        if y < noise_rows {
            seed = seed.wrapping_mul(6364136223846793005).wrapping_add(1);
            *pixel = Rgb([(seed >> 56) as u8, (seed >> 48) as u8, (seed >> 40) as u8]);
        } else {
            *pixel = Rgb([((x + y) % 251) as u8, ((x * 2) % 241) as u8, 120]);
        }
    }
    let mut bytes = Vec::new();
    DynamicImage::ImageRgb8(img)
        .write_to(&mut Cursor::new(&mut bytes), ImageFormat::Png)
        .expect("生成 benchmark PNG 失败");
    bytes
}

fn extract_anthropic_outbound_images(req_body: &str) -> Vec<(String, DynamicImage)> {
    let payload: Value = serde_json::from_str(req_body).expect("请求体应为合法 JSON");
    let mut out = Vec::new();
    if let Some(messages) = payload["messages"].as_array() {
        for msg in messages {
            if let Some(blocks) = msg["content"].as_array() {
                for block in blocks {
                    if block["type"].as_str() == Some("image")
                        && let Some(data) = block["source"]["data"].as_str()
                    {
                        let media_type = block["source"]["media_type"]
                            .as_str()
                            .unwrap_or("")
                            .to_owned();
                        let decoded_bytes = BASE64_STANDARD
                            .decode(data)
                            .expect("出站 Base64 应合法解码");
                        let dyn_img =
                            image::load_from_memory(&decoded_bytes).expect("出站图片字节应可解码");
                        out.push((media_type, dyn_img));
                    }
                }
            }
        }
    }
    out
}

#[cfg(windows)]
fn sample_process_memory_bytes() -> (u64, u64) {
    let pid = std::process::id();
    let script = format!(
        "$p = Get-Process -Id {pid} -ErrorAction SilentlyContinue; if ($p) {{ \"$($p.WorkingSet64),$($p.PeakWorkingSet64)\" }}"
    );
    let output = std::process::Command::new("powershell")
        .args(["-NoProfile", "-Command", &script])
        .output();
    if let Ok(out) = output
        && out.status.success()
    {
        let text = String::from_utf8_lossy(&out.stdout);
        let mut parts = text.trim().split(',');
        if let (Some(ws), Some(peak)) = (parts.next(), parts.next())
            && let (Ok(w), Ok(p)) = (ws.trim().parse::<u64>(), peak.trim().parse::<u64>())
        {
            return (w, p);
        }
    }
    (0, 0)
}

#[cfg(not(windows))]
fn sample_process_memory_bytes() -> (u64, u64) {
    (0, 0)
}

#[tokio::test]
async fn blob_ref_intake_roundtrip_and_missing_or_overflow_leaves_zero_empty_sessions() {
    let tmp = temp_dir("blob-ref-contract");
    let ws = tmp.workspace("repo");
    let img_path = ws.join("picked.png");
    std::fs::write(&img_path, decode_base64_strict(VALID_1X1_PNG_B64).unwrap()).unwrap();

    let inner_storage = Arc::new(InMemoryStorage::new());
    let counting = Arc::new(CountingAttachmentStorage {
        inner: Arc::clone(&inner_storage),
        load_blob_calls: AtomicUsize::new(0),
    });
    let driver = Arc::new(MemoryDriver::default());
    let creds = Arc::new(TestCredentialStore::with_driver(
        "blob-ref-contract",
        driver,
    ));
    let (base_url, recorded) =
        spawn_http_server(vec![MockReply::sse(anthropic_sse_text("BlobRef OK"))]).await;

    let runtime = Arc::new(
        ChatRuntime::with_components(tmp.config_dir(), creds, no_proxy_client())
            .unwrap()
            .with_storage(Arc::clone(&counting) as Arc<dyn Storage>),
    );
    runtime
        .save_provider_profile(anthropic_profile_input(
            TEST_MODEL,
            base_url,
            AuthModeDto::ApiKey,
            Some(SecretString::new("sk-ant-valid-blob-ref")),
            false,
        ))
        .await
        .unwrap();

    // 1. 缺失 BlobRef 发送新建会话：同步返 InvalidInput，零空会话、零 HTTP 请求、不发 StartRunAck
    let (s_missing, _c_missing) = capture_channel(Some(Arc::clone(&runtime)));
    let err_missing = runtime
        .send_message(
            SendMessageInput {
                session_id: None,
                content: "缺失引用".into(),
                attachments: vec![ImageAttachmentInput::BlobRef {
                    sha256: "f".repeat(64),
                }],
                ..Default::default()
            },
            s_missing,
        )
        .await
        .expect_err("缺失 BlobRef 必须在建会话前同步拒收");
    assert_eq!(err_missing.code, IpcErrorCode::InvalidInput);
    assert!(
        inner_storage.list_sessions().await.unwrap().is_empty(),
        "缺失 BlobRef 不得残留空会话"
    );
    assert!(recorded.lock().unwrap().is_empty());

    // 2. 通过 intake_image_files 预暂存轻量选图（仅返 sha256 元数据）
    let picked = runtime
        .intake_image_files(std::slice::from_ref(&img_path), None)
        .await
        .unwrap();
    assert_eq!(picked.files.len(), 1);
    assert_eq!(picked.rejected_count, 0);
    let sha = picked.files[0].sha256.clone();

    // 3. 预暂存大图在整请求总字节超限时同样在 create_session 前同步拒收且零空会话残留
    let big_bytes =
        decode_base64_strict(&build_noisy_compliant_png_b64(1100, 1050, 0x7777)).unwrap();
    let big_path = ws.join("big_45mb_b64.png");
    std::fs::write(&big_path, &big_bytes).unwrap();
    let big_picked = runtime
        .intake_image_files(std::slice::from_ref(&big_path), None)
        .await
        .unwrap();
    let big_sha = big_picked.files[0].sha256.clone();
    let (s_over, _c_over) = capture_channel(Some(Arc::clone(&runtime)));
    let err_over = runtime
        .send_message(
            SendMessageInput {
                session_id: None,
                content: "5张预暂存大图超限".into(),
                attachments: vec![ImageAttachmentInput::BlobRef { sha256: big_sha }; 5],
                ..Default::default()
            },
            s_over,
        )
        .await
        .expect_err("预暂存 BlobRef 超整请求预算必须在建会话前同步拒收");
    assert_eq!(err_over.code, IpcErrorCode::InvalidInput);
    assert!(
        inner_storage.list_sessions().await.unwrap().is_empty(),
        "预暂存大图超限不得残留空会话"
    );

    // 4. 正常 BlobRef 发送成功，step 0 零重复 load_attachment_blob（preflight 已加载 1 次并移交复用）
    counting.load_blob_calls.store(0, Ordering::SeqCst);
    let (s_ok, c_ok) = capture_channel(Some(Arc::clone(&runtime)));
    let ack = runtime
        .send_message(
            SendMessageInput {
                session_id: None,
                content: "预暂存发送".into(),
                attachments: vec![ImageAttachmentInput::BlobRef {
                    sha256: sha.clone(),
                }],
                ..Default::default()
            },
            s_ok,
        )
        .await
        .unwrap();
    assert_eq!(ack.attachments.len(), 1);
    assert_eq!(ack.attachments[0].sha256, sha);
    let _ = c_ok.wait_finished().await;
    assert_eq!(
        counting.load_blob_calls.load(Ordering::SeqCst),
        1,
        "BlobRef 发送仅在 preflight 加载 1 次，step 0 复用预检副本"
    );
}

#[tokio::test]
async fn e2e_scenario1_long_png_upload_and_read_dedup_consistency() {
    let tmp = temp_dir("e2e-s1-long-png");
    let ws = tmp.workspace("repo");
    let png_bytes = build_tall_1080x10000_png_bytes(0x1111_2222);
    assert!(
        png_bytes.len() > 1_000_000 && png_bytes.len() <= MAX_TOOL_IMAGE_BYTES,
        "1080x10000 测试 PNG 应约 ~2 MiB（实际 {} B）以同时支持上传与 read",
        png_bytes.len()
    );
    let png_path = ws.join("tall_1080x10000.png");
    std::fs::write(&png_path, &png_bytes).unwrap();

    let storage = Arc::new(InMemoryStorage::new());
    let driver = Arc::new(MemoryDriver::default());
    let creds = Arc::new(TestCredentialStore::with_driver("e2e-s1", driver));
    let (base_url, recorded) = spawn_http_server(vec![
        MockReply::sse(sse_redacted_then_tool_use(
            "tu_tall_read",
            "read",
            &serde_json::json!({ "path": "tall_1080x10000.png" }),
        )),
        MockReply::sse(anthropic_sse_text("已完整分析长图")),
    ])
    .await;

    let runtime = Arc::new(
        ChatRuntime::with_components(tmp.config_dir(), creds, no_proxy_client())
            .unwrap()
            .with_storage(Arc::clone(&storage) as Arc<dyn Storage>),
    );
    runtime
        .save_provider_profile(anthropic_profile_input(
            "claude-sonnet-4-5",
            base_url,
            AuthModeDto::ApiKey,
            Some(SecretString::new("sk-ant-valid-s1")),
            false,
        ))
        .await
        .unwrap();

    let picked = runtime
        .intake_image_files(std::slice::from_ref(&png_path), None)
        .await
        .unwrap();
    assert_eq!(picked.files.len(), 1);
    let user_picked = &picked.files[0];
    assert_eq!((user_picked.width, user_picked.height), (1080, 10000));
    assert_eq!(user_picked.byte_size, png_bytes.len() as u64);

    let (sink, cap) = capture_channel(Some(Arc::clone(&runtime)));
    let ack = runtime
        .send_message(
            SendMessageInput {
                session_id: None,
                content: "上传长图并用read检查同文件".into(),
                workspace_root: Some(ws.to_string_lossy().into_owned()),
                attachments: vec![ImageAttachmentInput::BlobRef {
                    sha256: user_picked.sha256.clone(),
                }],
                ..Default::default()
            },
            sink,
        )
        .await
        .unwrap();
    let events = cap.wait_finished().await;
    assert!(matches!(
        &events.last().unwrap().event,
        ChatStreamEvent::RunFinished {
            outcome: RunFinishedOutcomeDto::Completed,
            ..
        }
    ));

    // 用户上传与 read 工具返回必须共享同一 sha256 且宽高/字节一致
    let detail = runtime
        .get_session_detail(SessionIdInput {
            session_id: ack.session_id,
        })
        .await
        .unwrap();
    let user_att = &detail.messages[0].attachments[0];
    assert_eq!(user_att.sha256, user_picked.sha256);
    assert_eq!((user_att.width, user_att.height), (1080, 10000));

    let tool_ref = detail.messages[1]
        .steps
        .iter()
        .flat_map(|s| s.tool_calls.iter())
        .filter_map(|tc| tc.output.as_ref())
        .flat_map(|out| out.content.iter())
        .find_map(|c| match c {
            ToolResultContentDto::ImageRef { image_ref } => Some(image_ref),
            ToolResultContentDto::Text { .. } | ToolResultContentDto::Image { .. } => None,
        })
        .expect("read 工具必须产出 ToolImageRef");
    assert_eq!(tool_ref.sha256, user_att.sha256);
    assert_eq!((tool_ref.width, tool_ref.height), (1080, 10000));
    assert_eq!(tool_ref.byte_size, user_att.byte_size);

    // 出站模型视图保持竖图方向（宽 < 高）与完整首尾色带，无裁剪失真
    let reqs = recorded.lock().unwrap();
    let outbound_step0 = extract_anthropic_outbound_images(&reqs[0].body);
    assert_eq!(outbound_step0.len(), 1);
    let (ow, oh) = outbound_step0[0].1.dimensions();
    assert_eq!(
        (ow, oh),
        compute_outbound_image_dimensions(
            1080,
            10000,
            ProtocolKind::AnthropicMessages,
            "claude-sonnet-4-5"
        )
    );
    assert!(oh > ow, "出站长图必须保持竖图比例: {ow}x{oh}");
}

#[tokio::test]
async fn e2e_scenario2_long_png_switches_2000px_and_opus47_2576px_from_original() {
    let tmp = temp_dir("e2e-s2-switch-model");
    let ws = tmp.workspace("repo");
    let png_bytes = build_tall_1080x10000_png_bytes(0x3333_4444);
    let png_path = ws.join("tall.png");
    std::fs::write(&png_path, &png_bytes).unwrap();

    let storage = Arc::new(InMemoryStorage::new());
    let driver = Arc::new(MemoryDriver::default());
    let creds = Arc::new(TestCredentialStore::with_driver("e2e-s2", driver));
    let (base_url, recorded) = spawn_http_server(vec![
        MockReply::sse(anthropic_sse_text("2000px 视图完成")),
        MockReply::sse(anthropic_sse_text("opus 4.7 2576px 视图完成")),
    ])
    .await;

    let runtime = Arc::new(
        ChatRuntime::with_components(tmp.config_dir(), creds, no_proxy_client())
            .unwrap()
            .with_storage(Arc::clone(&storage) as Arc<dyn Storage>),
    );
    let mut profile = anthropic_profile_input(
        "custom-vision",
        base_url,
        AuthModeDto::ApiKey,
        Some(SecretString::new("sk-ant-valid-s2")),
        false,
    );
    profile.custom_models = vec!["custom-vision".into(), "claude-opus-4-7".into()];
    runtime.save_provider_profile(profile).await.unwrap();

    let picked = runtime
        .intake_image_files(std::slice::from_ref(&png_path), None)
        .await
        .unwrap();
    let sha = picked.files[0].sha256.clone();

    // Round 1: custom-vision 默认保守长边 2000px => 216x2000
    let (s1, c1) = capture_channel(Some(Arc::clone(&runtime)));
    let ack1 = runtime
        .send_message(
            SendMessageInput {
                session_id: None,
                content: "第1轮默认2000px查看".into(),
                attachments: vec![ImageAttachmentInput::BlobRef {
                    sha256: sha.clone(),
                }],
                ..Default::default()
            },
            s1,
        )
        .await
        .unwrap();
    let _ = c1.wait_finished().await;

    // 切换活跃模型为 claude-opus-4-7（长边 2576px）并在同一会话续问
    runtime
        .set_active_model(SetActiveModelInput {
            profile_id: TEST_CUSTOM_PROFILE_ID.into(),
            model: "claude-opus-4-7".into(),
        })
        .await
        .unwrap();
    let (s2, c2) = capture_channel(Some(Arc::clone(&runtime)));
    runtime
        .send_message(
            SendMessageInput {
                session_id: Some(ack1.session_id),
                content: "第2轮切换opus-4-7以2576px重查同一原图".into(),
                ..Default::default()
            },
            s2,
        )
        .await
        .unwrap();
    let _ = c2.wait_finished().await;

    let reqs = recorded.lock().unwrap();
    assert_eq!(reqs.len(), 2);
    let imgs_r1 = extract_anthropic_outbound_images(&reqs[0].body);
    let imgs_r2 = extract_anthropic_outbound_images(&reqs[1].body);
    assert_eq!(imgs_r1[0].1.dimensions(), (216, 2000));
    assert_eq!(imgs_r2[0].1.dimensions(), (278, 2576));

    // 校验 2576px 图顶部偏红、底部偏蓝，证明直接由原始 1080x10000 缩放全画幅而非从旧副本裁切或二次放大
    let top_px = imgs_r2[0].1.get_pixel(139, 10).0;
    let bot_px = imgs_r2[0].1.get_pixel(139, 2565).0;
    assert!(top_px[0] > top_px[2] + 80, "顶部应保留红色带：{top_px:?}");
    assert!(
        bot_px[2] > bot_px[0] + 80,
        "底部应完整保留蓝色带：{bot_px:?}"
    );
    assert_eq!(
        storage
            .load_attachment_blob(&sha)
            .await
            .unwrap()
            .unwrap()
            .bytes,
        png_bytes,
        "底层存储原件必须始终一字未改"
    );
}

#[tokio::test]
async fn e2e_scenario3_multiturn_estimation_alignment_unknown_1600_and_overflow_rejection() {
    // 1. 估算器对未知规则严格回退 1600；对已知视觉规则使用与出站一致的缩放宽高
    assert_eq!(
        estimate_image_tokens(
            1080,
            10000,
            ProtocolKind::AnthropicMessages,
            "unknown-vision-x"
        ),
        IMAGE_TOKEN_ESTIMATE
    );
    assert_eq!(IMAGE_TOKEN_ESTIMATE, 1600);

    let (w_opus, h_opus) = compute_outbound_image_dimensions(
        1080,
        10000,
        ProtocolKind::AnthropicMessages,
        "claude-opus-4-7",
    );
    assert_eq!((w_opus, h_opus), (278, 2576));
    let expected_opus_tokens =
        ((u64::from(w_opus).div_ceil(28)) * (u64::from(h_opus).div_ceil(28))).clamp(1, 4784);
    assert_eq!(
        estimate_image_tokens(
            1080,
            10000,
            ProtocolKind::AnthropicMessages,
            "claude-opus-4-7"
        ),
        expected_opus_tokens
    );
    assert_eq!(
        outbound_image_max_edge(ProtocolKind::AnthropicMessages, "unknown-vision-x"),
        2000
    );

    // 2. 多图长对话缩放尺寸与上下文估算一致，整请求预算超限同步拒收且保原历史完整
    let tmp = temp_dir("e2e-s3-estimate-align");
    let ws = tmp.workspace("repo");
    let img_3000x2000 = build_large_noisy_png_bytes(3000, 2000, 120, 0x5555);
    let p1 = ws.join("wide.png");
    std::fs::write(&p1, &img_3000x2000).unwrap();

    let storage = Arc::new(InMemoryStorage::new());
    let driver = Arc::new(MemoryDriver::default());
    let creds = Arc::new(TestCredentialStore::with_driver("e2e-s3", driver));
    let (base_url, recorded) =
        spawn_http_server(vec![MockReply::sse(anthropic_sse_text("对齐完成"))]).await;
    let runtime = Arc::new(
        ChatRuntime::with_components(tmp.config_dir(), creds, no_proxy_client())
            .unwrap()
            .with_storage(Arc::clone(&storage) as Arc<dyn Storage>),
    );
    runtime
        .save_provider_profile(anthropic_profile_input(
            "claude-sonnet-4-5",
            base_url,
            AuthModeDto::ApiKey,
            Some(SecretString::new("sk-ant-valid-s3")),
            false,
        ))
        .await
        .unwrap();

    let picked = runtime
        .intake_image_files(std::slice::from_ref(&p1), None)
        .await
        .unwrap();
    let wide_sha = picked.files[0].sha256.clone();

    let (s1, c1) = capture_channel(Some(Arc::clone(&runtime)));
    let ack1 = runtime
        .send_message(
            SendMessageInput {
                session_id: None,
                content: "对齐测试".into(),
                attachments: vec![ImageAttachmentInput::BlobRef { sha256: wide_sha }],
                ..Default::default()
            },
            s1,
        )
        .await
        .unwrap();
    let _ = c1.wait_finished().await;

    let reqs = recorded.lock().unwrap();
    let out_imgs = extract_anthropic_outbound_images(&reqs[0].body);
    assert_eq!(
        out_imgs[0].1.dimensions(),
        compute_outbound_image_dimensions(
            3000,
            2000,
            ProtocolKind::AnthropicMessages,
            "claude-sonnet-4-5"
        )
    );
    drop(reqs);

    let large_b64 = build_noisy_compliant_png_b64(1100, 1050, 0x9999);
    let big_bytes = decode_base64_strict(&large_b64).unwrap();
    let big_path = ws.join("big_45mb.png");
    std::fs::write(&big_path, &big_bytes).unwrap();
    let big_picked = runtime
        .intake_image_files(std::slice::from_ref(&big_path), None)
        .await
        .unwrap();
    let big_sha = big_picked.files[0].sha256.clone();

    let (s_over, _c_over) = capture_channel(Some(Arc::clone(&runtime)));
    let msgs_before = storage.load_messages(&ack1.session_id).await.unwrap().len();
    let err_over = runtime
        .send_message(
            SendMessageInput {
                session_id: Some(ack1.session_id.clone()),
                content: "触发整请求总字节超限".into(),
                attachments: vec![ImageAttachmentInput::BlobRef { sha256: big_sha }; 5],
                ..Default::default()
            },
            s_over,
        )
        .await
        .expect_err("5 张 4.5MB + 历史图必超 20MB 上限");
    assert_eq!(err_over.code, IpcErrorCode::InvalidInput);
    assert_eq!(
        storage.load_messages(&ack1.session_id).await.unwrap().len(),
        msgs_before,
        "整请求超限拒收不得修改已有会话历史"
    );
}

#[tokio::test]
async fn e2e_scenario4_five_round_large_image_benchmark() {
    let tmp = temp_dir("e2e-s4-bench");
    let ws = tmp.workspace("repo");

    // 构建同一组 3 张大图（含 1080x10000 长图 + 2400x1800 横图 + 2200x1600 横图）
    let img_specs = [
        ("bench_tall.png", build_tall_1080x10000_png_bytes(0xA1A1)),
        (
            "bench_wide1.png",
            build_large_noisy_png_bytes(2400, 1800, 420, 0xB2B2),
        ),
        (
            "bench_wide2.png",
            build_large_noisy_png_bytes(2200, 1600, 440, 0xC3C3),
        ),
    ];
    let mut paths = Vec::with_capacity(3);
    let mut raw_total_bytes = 0u64;
    for (name, bytes) in &img_specs {
        raw_total_bytes += bytes.len() as u64;
        let p = ws.join(name);
        std::fs::write(&p, bytes).unwrap();
        paths.push(p);
    }

    let storage = Arc::new(InMemoryStorage::new());
    let driver = Arc::new(MemoryDriver::default());
    let creds = Arc::new(TestCredentialStore::with_driver("e2e-s4", driver));
    let (base_url, recorded) = spawn_http_server(vec![
        MockReply::sse(anthropic_sse_text("R1")),
        MockReply::sse(anthropic_sse_text("R2")),
        MockReply::sse(anthropic_sse_text("R3")),
        MockReply::sse(anthropic_sse_text("R4")),
        MockReply::sse(anthropic_sse_text("R5")),
    ])
    .await;

    let runtime = Arc::new(
        ChatRuntime::with_components(tmp.config_dir(), creds, no_proxy_client())
            .unwrap()
            .with_storage(Arc::clone(&storage) as Arc<dyn Storage>),
    );
    runtime
        .save_provider_profile(anthropic_profile_input(
            "claude-sonnet-4-5",
            base_url,
            AuthModeDto::ApiKey,
            Some(SecretString::new("sk-ant-valid-bench")),
            false,
        ))
        .await
        .unwrap();

    let t_intake = Instant::now();
    let picked = runtime.intake_image_files(&paths, None).await.unwrap();
    let intake_ms = t_intake.elapsed().as_secs_f64() * 1000.0;
    assert_eq!(picked.files.len(), 3);
    let group_inputs: Vec<ImageAttachmentInput> = picked
        .files
        .iter()
        .map(|f| ImageAttachmentInput::BlobRef {
            sha256: f.sha256.clone(),
        })
        .collect();

    let (ws_before, peak_before) = sample_process_memory_bytes();
    println!(
        "[T-143 BENCH] intake_ms={intake_ms:.2} group_raw_bytes={raw_total_bytes} mem_before_ws_mib={:.2} mem_before_peak_mib={:.2}",
        ws_before as f64 / (1024.0 * 1024.0),
        peak_before as f64 / (1024.0 * 1024.0),
    );

    let mut session_id: Option<String> = None;
    for round in 1..=5usize {
        let (sink, cap) = capture_channel(Some(Arc::clone(&runtime)));
        let t_round = Instant::now();
        let ack = runtime
            .send_message(
                SendMessageInput {
                    session_id: session_id.clone(),
                    content: format!("第{round}轮大图连续请求"),
                    attachments: group_inputs.clone(),
                    ..Default::default()
                },
                sink,
            )
            .await
            .unwrap();
        if session_id.is_none() {
            session_id = Some(ack.session_id.clone());
        }
        let events = cap.wait_finished().await;
        let round_ms = t_round.elapsed().as_secs_f64() * 1000.0;
        assert!(matches!(
            &events.last().unwrap().event,
            ChatStreamEvent::RunFinished {
                outcome: RunFinishedOutcomeDto::Completed,
                ..
            }
        ));
        let (ws_now, peak_now) = sample_process_memory_bytes();
        println!(
            "[T-143 BENCH] round={round} total_images={} round_ms={round_ms:.2} ws_mib={:.2} peak_mib={:.2}",
            round * 3,
            ws_now as f64 / (1024.0 * 1024.0),
            peak_now as f64 / (1024.0 * 1024.0),
        );
    }

    let reqs = recorded.lock().unwrap();
    assert_eq!(reqs.len(), 5);
    assert_eq!(extract_anthropic_outbound_images(&reqs[4].body).len(), 15);
}
