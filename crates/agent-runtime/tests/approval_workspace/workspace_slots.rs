use std::fs;
use std::sync::{Arc, Barrier};

use agent_core::{SessionRecord, Storage};
use agent_runtime::{
    ApprovalDecisionDto, ApprovalRiskLevelDto, CancelRunInput, ChatStreamEvent, InMemoryStorage,
    IpcErrorCode, ResolveApprovalInput, RunFinishedOutcomeDto, SendMessageInput, SessionIdInput,
    SetSessionWorkspaceInput,
};
use serde_json::json;
use tokio::sync::Notify;

use crate::common::http_mock::{
    anthropic_sse_text, anthropic_sse_tool_use, capture_channel, spawn_sse_server,
};

use super::support::{
    GatedWorkspaceStorage, TEST_MODEL, configure_ask_for_mutating_tools, make_configured_runtime,
    resolve_approval, save_anthropic_profile, temp_dir,
};

#[tokio::test]
async fn unbound_session_has_no_builtin_tools_and_deleted_workspace_returns_invalid_workspace() {
    let tmp = temp_dir("unbound-and-deleted");
    let (base_url, recorded) = spawn_sse_server(vec![
        anthropic_sse_tool_use("call_ghost", "file_read", json!({ "path": "README.md" })),
        anthropic_sse_text("无法读取未注册工具"),
    ])
    .await;
    let storage: Arc<dyn Storage> = Arc::new(InMemoryStorage::new());
    let runtime = make_configured_runtime(&tmp, base_url, Some(storage), Vec::new()).await;

    // 1. 未绑定工作区会话：不向模型暴露 file_* / terminal_exec 工具，幻觉调用返回 is_error: true。
    let (ch, stream) = capture_channel(None);
    let ack = runtime
        .send_message(
            SendMessageInput {
                session_id: None,
                content: "纯对话测试".into(),
                workspace_root: None,
            },
            ch,
        )
        .await
        .expect("未绑定工作区纯对话应启动成功");
    assert_eq!(ack.workspace_root, None);
    let events = stream.wait_finished().await;
    assert!(events.iter().any(|e| matches!(
        &e.event,
        ChatStreamEvent::ToolCallFinished { output, .. } if output.is_error
    )));
    assert!(events.iter().any(|e| matches!(
        &e.event,
        ChatStreamEvent::RunFinished {
            outcome: RunFinishedOutcomeDto::Completed,
            ..
        }
    )));
    {
        let reqs = recorded.lock().expect("锁中毒");
        let first_body = reqs[0].body_json();
        let exposed_names: Vec<&str> = first_body["tools"]
            .as_array()
            .map(|arr| arr.iter().filter_map(|t| t["name"].as_str()).collect())
            .unwrap_or_default();
        assert_eq!(
            exposed_names,
            vec!["terminal_list", "terminal_read"],
            "未绑定工作区会话仅允许暴露全局用户终端只读观测工具，不得暴露 file_* 或 terminal_exec：{:?}",
            first_body.get("tools")
        );
    }

    // 2. 已有会话在 send_message 传 workspaceRoot 必须被拒（INVALID_INPUT）。
    let (ch_bad, _) = capture_channel(None);
    let ws = tmp.subdir("ws_ok");
    let bad_send = runtime
        .send_message(
            SendMessageInput {
                session_id: Some(ack.session_id.clone()),
                content: "hi".into(),
                workspace_root: Some(ws.to_string_lossy().into_owned()),
            },
            ch_bad,
        )
        .await
        .expect_err("已有会话传 workspaceRoot 必须拒绝");
    assert_eq!(bad_send.code, IpcErrorCode::InvalidInput);

    // 3. 绑定工作区后删除目录：send_message 同步返回 INVALID_WORKSPACE 且不占锁。
    let before = runtime
        .get_session_detail(SessionIdInput {
            session_id: ack.session_id.clone(),
        })
        .await
        .expect("读取详情失败");
    let bound = runtime
        .set_session_workspace(SetSessionWorkspaceInput {
            session_id: ack.session_id.clone(),
            workspace_root: Some(ws.to_string_lossy().into_owned()),
        })
        .await
        .expect("绑定有效目录应成功");
    assert!(bound.workspace_root.is_some());
    assert_eq!(
        bound.updated_at_ms, before.session.updated_at_ms,
        "绑定工作区不得改写 updatedAtMs"
    );

    fs::remove_dir_all(&ws).expect("删除工作区目录失败");
    let (ch_deleted, stream_deleted) = capture_channel(None);
    let err = runtime
        .send_message(
            SendMessageInput {
                session_id: Some(ack.session_id.clone()),
                content: "继续对话".into(),
                workspace_root: None,
            },
            ch_deleted,
        )
        .await
        .expect_err("失效工作区必须在启动前返回 INVALID_WORKSPACE");
    assert_eq!(err.code, IpcErrorCode::InvalidWorkspace);
    assert!(!runtime.is_session_active(&ack.session_id));
    assert!(stream_deleted.snapshot().is_empty());
}

#[tokio::test]
async fn invalid_workspace_paths_rejected_and_clear_workspace_restores_unbound() {
    let tmp = temp_dir("invalid-ws-paths");
    let (base_url, recorded) = spawn_sse_server(vec![anthropic_sse_text("ok")]).await;
    let storage: Arc<dyn Storage> = Arc::new(InMemoryStorage::new());
    let runtime = make_configured_runtime(&tmp, base_url, Some(storage), Vec::new()).await;

    let (ch, stream) = capture_channel(None);
    let ack = runtime
        .send_message(
            SendMessageInput {
                session_id: None,
                content: "建会话".into(),
                workspace_root: None,
            },
            ch,
        )
        .await
        .expect("启动会话失败");
    stream.wait_finished().await;

    let ws = tmp.subdir("ws_ok");
    runtime
        .set_session_workspace(SetSessionWorkspaceInput {
            session_id: ack.session_id.clone(),
            workspace_root: Some(ws.to_string_lossy().into_owned()),
        })
        .await
        .expect("绑定有效目录应成功");

    let sessions_before = runtime.list_sessions().await.expect("列举会话失败").len();
    let reqs_before = recorded.lock().expect("锁中毒").len();
    let missing_path = tmp
        .path
        .join("never_created_dir")
        .to_string_lossy()
        .into_owned();
    for bad in [
        ".",
        "relative/dir",
        r"\\server\share\x",
        r"\\.\PhysicalDrive0",
        missing_path.as_str(),
    ] {
        let ws_err = runtime
            .set_session_workspace(SetSessionWorkspaceInput {
                session_id: ack.session_id.clone(),
                workspace_root: Some(bad.into()),
            })
            .await
            .expect_err(&format!(
                "set_session_workspace 非法工作区 `{bad}` 必须拒绝"
            ));
        assert_eq!(ws_err.code, IpcErrorCode::InvalidWorkspace);

        let (ch_new_bad, stream_new_bad) = capture_channel(None);
        let new_send_err = runtime
            .send_message(
                SendMessageInput {
                    session_id: None,
                    content: "带非法工作区新建会话".into(),
                    workspace_root: Some(bad.into()),
                },
                ch_new_bad,
            )
            .await
            .expect_err(&format!(
                "新建会话 send_message 非法工作区 `{bad}` 必须拒绝"
            ));
        assert_eq!(new_send_err.code, IpcErrorCode::InvalidWorkspace);
        assert!(stream_new_bad.snapshot().is_empty());
    }
    assert_eq!(
        runtime.list_sessions().await.expect("列举会话失败").len(),
        sessions_before,
        "新建会话携带非法 workspaceRoot 失败时不得创建残留会话"
    );
    assert_eq!(
        recorded.lock().expect("锁中毒").len(),
        reqs_before,
        "非法 workspaceRoot 须在调用上游模型前直接拦截"
    );

    let cleared = runtime
        .set_session_workspace(SetSessionWorkspaceInput {
            session_id: ack.session_id.clone(),
            workspace_root: None,
        })
        .await
        .expect("清除工作区应成功");
    assert_eq!(cleared.workspace_root, None);
}

#[tokio::test]
async fn updating_workspace_slot_blocks_concurrent_send_delete_and_workspace_change() {
    let tmp = temp_dir("toctou-ws");
    let ws1 = tmp.subdir("ws1");
    let ws2 = tmp.subdir("ws2");
    let entered = Arc::new(Notify::new());
    let release = Arc::new(Notify::new());
    let gated = Arc::new(GatedWorkspaceStorage {
        inner: InMemoryStorage::new(),
        entered: Arc::clone(&entered),
        release: Arc::clone(&release),
    });
    gated
        .create_session(SessionRecord {
            id: "sess-ws-lock".into(),
            title: "工作区互斥测试".into(),
            model: Some(TEST_MODEL.into()),
            workspace_root: None,
            created_at_ms: 100,
            updated_at_ms: 100,
        })
        .await
        .expect("创建测试会话失败");

    let runtime = make_configured_runtime(
        &tmp,
        "http://127.0.0.1:9".into(),
        Some(gated as Arc<dyn Storage>),
        Vec::new(),
    )
    .await;

    let rt_bg = Arc::clone(&runtime);
    let ws1_str = ws1.to_string_lossy().into_owned();
    let update_task = tokio::spawn(async move {
        rt_bg
            .set_session_workspace(SetSessionWorkspaceInput {
                session_id: "sess-ws-lock".into(),
                workspace_root: Some(ws1_str),
            })
            .await
    });
    entered.notified().await;

    let (ch, _) = capture_channel(None);
    assert_eq!(
        runtime
            .send_message(
                SendMessageInput {
                    session_id: Some("sess-ws-lock".into()),
                    content: "并发发送".into(),
                    workspace_root: None,
                },
                ch,
            )
            .await
            .unwrap_err()
            .code,
        IpcErrorCode::RunAlreadyActive
    );
    assert_eq!(
        runtime
            .delete_session(SessionIdInput {
                session_id: "sess-ws-lock".into(),
            })
            .await
            .unwrap_err()
            .code,
        IpcErrorCode::RunAlreadyActive
    );
    assert_eq!(
        runtime
            .set_session_workspace(SetSessionWorkspaceInput {
                session_id: "sess-ws-lock".into(),
                workspace_root: Some(ws2.to_string_lossy().into_owned()),
            })
            .await
            .unwrap_err()
            .code,
        IpcErrorCode::RunAlreadyActive
    );

    release.notify_one();
    let updated = update_task
        .await
        .expect("等待工作区更新任务失败")
        .expect("放行后更新应成功");
    assert!(updated.workspace_root.is_some());
}

#[tokio::test]
async fn concurrent_sessions_isolate_colliding_tool_use_ids_and_cancel_while_pending() {
    let tmp = temp_dir("concurrency-isolate");
    let ws1 = tmp.subdir("s1_ws");
    let ws2 = tmp.subdir("s2_ws");

    let (base_url_s1, _) = spawn_sse_server(vec![
        anthropic_sse_tool_use(
            "call_1",
            "file_write",
            json!({ "path": "from_s1.txt", "content": "s1" }),
        ),
        anthropic_sse_text("s1 done"),
    ])
    .await;
    let (base_url_s2, _) = spawn_sse_server(vec![
        anthropic_sse_tool_use(
            "call_1",
            "file_write",
            json!({ "path": "from_s2.txt", "content": "s2" }),
        ),
        anthropic_sse_text("s2 run1 done"),
    ])
    .await;

    let runtime = make_configured_runtime(&tmp, base_url_s1, None, Vec::new()).await;
    configure_ask_for_mutating_tools(&runtime).await;

    let (ch1, stream1) = capture_channel(None);
    let ack1 = runtime
        .send_message(
            SendMessageInput {
                session_id: None,
                content: "S1 写文件".into(),
                workspace_root: Some(ws1.to_string_lossy().into_owned()),
            },
            ch1,
        )
        .await
        .expect("S1 启动失败");
    let req1 = stream1.wait_for_approval(1).await;
    assert!(matches!(
        &req1.event,
        ChatStreamEvent::ApprovalRequested {
            tool_use_id,
            risk_level: ApprovalRiskLevelDto::Medium,
            ..
        } if tool_use_id == "call_1"
    ));

    // 运行中调用 set_session_workspace 必须返回 RUN_ALREADY_ACTIVE。
    assert_eq!(
        runtime
            .set_session_workspace(SetSessionWorkspaceInput {
                session_id: ack1.session_id.clone(),
                workspace_root: None,
            })
            .await
            .unwrap_err()
            .code,
        IpcErrorCode::RunAlreadyActive
    );

    // 切换 base_url 给 S2（S1 已拿快照继续走 base_url_s1）。
    save_anthropic_profile(
        &runtime,
        "mock-anthropic",
        base_url_s2,
        "sk-ant-t023-test-key-0002",
    )
    .await;

    let (ch2, stream2) = capture_channel(None);
    let ack2 = runtime
        .send_message(
            SendMessageInput {
                session_id: None,
                content: "S2 写文件".into(),
                workspace_root: Some(ws2.to_string_lossy().into_owned()),
            },
            ch2,
        )
        .await
        .expect("S2 启动失败");
    let _req2 = stream2.wait_for_approval(1).await;

    // 仅放行 S2：S2 恢复完成，S1 仍保持挂起。
    assert!(resolve_approval(
        &runtime,
        &ack2.session_id,
        &ack2.run_id,
        "call_1",
        ApprovalDecisionDto::Once,
        None,
    ));
    stream2.wait_finished().await;
    assert_eq!(
        fs::read_to_string(ws2.join("from_s2.txt")).expect("读取 s2 输出失败"),
        "s2"
    );
    assert!(
        runtime.is_session_active(&ack1.session_id),
        "S2 放行不得误唤醒 S1"
    );
    assert!(!ws1.join("from_s1.txt").exists());

    // 挂起期间 cancel_run 立即中止 S1 并释放锁。
    assert!(
        runtime
            .cancel_run(CancelRunInput {
                session_id: ack1.session_id.clone(),
                run_id: Some(ack1.run_id.clone()),
            })
            .expect("取消 S1 不应失败")
            .accepted
    );
    let s1_events = stream1.wait_finished().await;
    assert!(s1_events.iter().any(|e| matches!(
        &e.event,
        ChatStreamEvent::RunFinished {
            outcome: RunFinishedOutcomeDto::Cancelled,
            ..
        }
    )));
    assert!(!runtime.is_session_active(&ack1.session_id));
}

#[tokio::test]
async fn stale_run_id_ignored_and_concurrent_always_deny_race_never_leaks_rules() {
    let tmp = temp_dir("concurrency-race");
    let ws = tmp.subdir("s2_ws");
    let (base_url, _) = spawn_sse_server(vec![
        anthropic_sse_tool_use(
            "call_1",
            "file_write",
            json!({ "path": "from_s2.txt", "content": "s2" }),
        ),
        anthropic_sse_text("s2 run1 done"),
        anthropic_sse_tool_use(
            "call_1",
            "file_write",
            json!({ "path": "from_s2_run2.txt", "content": "s2-2" }),
        ),
        anthropic_sse_text("s2 run2 done"),
    ])
    .await;

    let runtime = make_configured_runtime(&tmp, base_url, None, Vec::new()).await;
    configure_ask_for_mutating_tools(&runtime).await;

    let (ch1, stream1) = capture_channel(None);
    let ack1 = runtime
        .send_message(
            SendMessageInput {
                session_id: None,
                content: "第一轮".into(),
                workspace_root: Some(ws.to_string_lossy().into_owned()),
            },
            ch1,
        )
        .await
        .expect("第一轮启动失败");
    stream1.wait_for_approval(1).await;
    assert!(resolve_approval(
        &runtime,
        &ack1.session_id,
        &ack1.run_id,
        "call_1",
        ApprovalDecisionDto::Once,
        None,
    ));
    stream1.wait_finished().await;

    // 用过期 runId 携带 "always" 撞击复用 "call_1" 的新运行：返回 resolved: false 且不污染规则。
    let (ch2, stream2) = capture_channel(None);
    let ack2 = runtime
        .send_message(
            SendMessageInput {
                session_id: Some(ack1.session_id.clone()),
                content: "第二轮".into(),
                workspace_root: None,
            },
            ch2,
        )
        .await
        .expect("第二轮启动失败");
    stream2.wait_for_approval(1).await;
    let stale_ack = runtime
        .resolve_approval(ResolveApprovalInput {
            session_id: ack1.session_id.clone(),
            run_id: ack1.run_id.clone(),
            tool_use_id: "call_1".into(),
            decision: ApprovalDecisionDto::Always,
            reason: None,
        })
        .expect("过期 runId 应幂等返回 resolved: false");
    assert!(!stale_ack.resolved);
    assert!(
        !runtime
            .session_approvals()
            .has_any_for_session(&ack1.session_id),
        "过期 runId 绝不得污染 SessionApprovalStore"
    );
    assert!(
        runtime.is_session_active(&ack1.session_id),
        "过期 runId 绝不得误放行新运行"
    );

    // 同一槽位并发 "always" 与 "deny"：仅一方生效，若 "deny" 胜出则零规则泄漏。
    let barrier = Arc::new(Barrier::new(2));
    let (rt_a, rt_d) = (Arc::clone(&runtime), Arc::clone(&runtime));
    let (b_a, b_d) = (Arc::clone(&barrier), Arc::clone(&barrier));
    let (sid_a, rid_a) = (ack1.session_id.clone(), ack2.run_id.clone());
    let (sid_d, rid_d) = (ack1.session_id.clone(), ack2.run_id.clone());

    let h_always = tokio::task::spawn_blocking(move || {
        b_a.wait();
        resolve_approval(
            &rt_a,
            &sid_a,
            &rid_a,
            "call_1",
            ApprovalDecisionDto::Always,
            None,
        )
    });
    let h_deny = tokio::task::spawn_blocking(move || {
        b_d.wait();
        resolve_approval(
            &rt_d,
            &sid_d,
            &rid_d,
            "call_1",
            ApprovalDecisionDto::Deny,
            Some("竞态拒绝"),
        )
    });
    let (won_always, won_deny) = tokio::join!(h_always, h_deny);
    let (won_always, won_deny) = (
        won_always.expect("always 线程不应 panic"),
        won_deny.expect("deny 线程不应 panic"),
    );
    assert_ne!(
        won_always, won_deny,
        "并发 always 与 deny 必须且仅有一方生效"
    );
    stream2.wait_finished().await;
    if won_deny {
        assert!(
            !runtime
                .session_approvals()
                .has_any_for_session(&ack1.session_id),
            "deny 胜出时绝不得泄漏 always 规则"
        );
        assert!(!ws.join("from_s2_run2.txt").exists());
    } else {
        assert!(
            runtime
                .session_approvals()
                .has_any_for_session(&ack1.session_id)
        );
        assert_eq!(
            fs::read_to_string(ws.join("from_s2_run2.txt")).expect("读取第二轮输出失败"),
            "s2-2"
        );
    }
}
