#![cfg(test)]
//! 异步审批裁决并发序列化、`optionId` 防伪造、工作区作用域写锁与精确回滚测试（ADR-0028）。

use std::path::PathBuf;
use std::sync::Arc;

use agent_core::{
    ApprovalDecision, ApprovalHandler, ApprovalMode, ApprovalPrompt, ApprovalRequest,
    RememberOption, RememberPayload, RememberScope,
};
use serde_json::json;

use crate::dto::{
    ApprovalDecisionDto, ChatStreamEvent, IpcErrorCode, ResolveApprovalInput, RevokeTrustTargetDto,
    RevokeWorkspaceTrustInput, RunFinishedOutcomeDto, SaveSecurityPolicyInput,
    SetSessionApprovalModeInput, SetWorkspaceContentTrustInput, TokenUsageDto,
    WorkspaceContentTrustDto,
};
use crate::policy_config::{DEFAULT_PROTECTED_PATHS, load_policy_config_or_default};
use crate::workspace::validate_and_canonicalize_workspace_root;

use super::super::registry::{RunApprovalContext, RunTerminalGuard, StreamEmitter};
use super::{MapCredentials, TempTestDir, build_test_runtime, collect_channel};

fn make_workspace_context(dir: &TempTestDir) -> (String, PathBuf, RunApprovalContext) {
    let ws_dir = dir.path().join("ws");
    let ext_dir = dir.path().join("ext");
    std::fs::create_dir_all(&ws_dir).expect("创建测试工作区失败");
    std::fs::create_dir_all(&ext_dir).expect("创建外部目录失败");
    let canonical = validate_and_canonicalize_workspace_root(&ws_dir.to_string_lossy())
        .expect("规范化测试工作区失败");
    let protected: Vec<String> = DEFAULT_PROTECTED_PATHS
        .iter()
        .map(|s| (*s).to_owned())
        .collect();
    let ctx = RunApprovalContext {
        canonical_workspace_root: Some(canonical.clone()),
        shell_kind: Some(crate::test_support::test_shell().kind),
        protected_paths: protected,
    };
    (canonical, ext_dir, ctx)
}

fn make_exec_request_with_remember(
    session_id: &str,
    tool_use_id: &str,
    shell: agent_core::ShellKind,
) -> ApprovalRequest {
    ApprovalRequest {
        session_id: session_id.to_owned(),
        step_index: 0,
        prompt: ApprovalPrompt {
            tool_use_id: tool_use_id.to_owned(),
            tool_name: "exec".to_owned(),
            reason: "执行终端命令需要确认".to_owned(),
            remember_options: vec![RememberOption {
                option_id: "cmd_prefix:cargo_test".to_owned(),
                label: "总是允许 `cargo test` 命令".to_owned(),
                payload: RememberPayload::CommandPrefix {
                    shell,
                    prefix: vec!["cargo".to_owned(), "test".to_owned()],
                },
            }],
        },
        arguments: json!({ "command": "cargo test" }),
    }
}

#[tokio::test]
async fn resolve_approval_unknown_session_and_stale_run_never_allocate_slots() {
    let dir = TempTestDir::new("unknown-stale");
    let runtime = build_test_runtime(&dir, Arc::new(MapCredentials::default()));

    for idx in 0..50 {
        let ack = runtime
            .resolve_approval(ResolveApprovalInput {
                session_id: format!("ghost-session-{idx}"),
                run_id: format!("stale-run-{idx}"),
                tool_use_id: "call-1".into(),
                decision: ApprovalDecisionDto::ApproveOnce,
            })
            .await
            .expect("未知会话应幂等返回 resolved=false");
        assert!(!ack.resolved);
    }
    assert_eq!(runtime.sessions.runs().active_slot_count(), 0);

    let (_cancel, _broker) = runtime
        .sessions
        .runs()
        .try_acquire("s-live", "run-live")
        .expect("抢占活跃槽位失败");
    let stale_ack = runtime
        .resolve_approval(ResolveApprovalInput {
            session_id: "s-live".into(),
            run_id: "wrong-run-id".into(),
            tool_use_id: "call-1".into(),
            decision: ApprovalDecisionDto::ApproveOnce,
        })
        .await
        .expect("过期 runId 应幂等返回 resolved=false");
    assert!(!stale_ack.resolved);

    runtime.sessions.runs().release("s-live", "run-live");
    assert_eq!(runtime.sessions.runs().active_slot_count(), 0);
}

#[tokio::test]
async fn resolve_approval_rejects_forged_option_id_and_unbound_workspace_scope_without_waking() {
    let dir = TempTestDir::new("anti-forgery");
    let runtime = build_test_runtime(&dir, Arc::new(MapCredentials::default()));
    let (cancel, broker) = runtime
        .sessions
        .runs()
        .try_acquire("s-forge", "run-forge")
        .unwrap();
    runtime.sessions.runs().set_running_approval_context(
        "s-forge",
        "run-forge",
        RunApprovalContext {
            canonical_workspace_root: None,
            shell_kind: None,
            protected_paths: vec!["**/.env".to_owned()],
        },
    );
    let _wait = broker.request_approval(
        ApprovalRequest {
            session_id: "s-forge".into(),
            step_index: 0,
            prompt: ApprovalPrompt {
                tool_use_id: "call-ext".into(),
                tool_name: "custom_fetch".into(),
                reason: "调用外部工具".into(),
                remember_options: vec![RememberOption {
                    option_id: "tool:custom_fetch".into(),
                    label: "总是允许 custom_fetch".into(),
                    payload: RememberPayload::Tool {
                        tool_name: "custom_fetch".into(),
                    },
                }],
            },
            arguments: json!({}),
        },
        cancel.cancel_token(),
    );

    // 1) 伪造不存在的 optionId：返回 INVALID_INPUT 且挂起槽位仍未被释放。
    let err_forge = runtime
        .resolve_approval(ResolveApprovalInput {
            session_id: "s-forge".into(),
            run_id: "run-forge".into(),
            tool_use_id: "call-ext".into(),
            decision: ApprovalDecisionDto::ApproveAndRemember {
                option_id: "tool:forged_other_tool".into(),
                scope: RememberScope::Session,
            },
        })
        .await
        .expect_err("伪造 optionId 必须返回 INVALID_INPUT");
    assert_eq!(err_forge.code, IpcErrorCode::InvalidInput);
    assert!(broker.is_pending_for("s-forge", "call-ext"));

    // 2) 未绑定工作区尝试 RememberScope::Workspace：返回 INVALID_INPUT 且不释放挂起槽位。
    let err_unbound = runtime
        .resolve_approval(ResolveApprovalInput {
            session_id: "s-forge".into(),
            run_id: "run-forge".into(),
            tool_use_id: "call-ext".into(),
            decision: ApprovalDecisionDto::ApproveAndRemember {
                option_id: "tool:custom_fetch".into(),
                scope: RememberScope::Workspace,
            },
        })
        .await
        .expect_err("未绑定工作区不可写 Workspace 级持久信任");
    assert_eq!(err_unbound.code, IpcErrorCode::InvalidInput);
    assert!(broker.is_pending_for("s-forge", "call-ext"));

    // 3) 合法 Session 级确认可成功解锁并写入 SessionTrust。
    let ok = runtime
        .resolve_approval(ResolveApprovalInput {
            session_id: "s-forge".into(),
            run_id: "run-forge".into(),
            tool_use_id: "call-ext".into(),
            decision: ApprovalDecisionDto::ApproveAndRemember {
                option_id: "tool:custom_fetch".into(),
                scope: RememberScope::Session,
            },
        })
        .await
        .unwrap();
    assert!(ok.resolved);
    assert!(runtime.session_trust().has_any_for_session("s-forge"));

    runtime.sessions.runs().release("s-forge", "run-forge");
}

#[tokio::test]
async fn resolve_approval_lock_prevents_concurrent_winners_and_polluting_workspace_or_session() {
    let dir = TempTestDir::new("concurrent-race");
    let (canonical, _ext_dir, ctx) = make_workspace_context(&dir);
    let runtime = Arc::new(build_test_runtime(
        &dir,
        Arc::new(MapCredentials::default()),
    ));
    let (cancel, broker) = runtime
        .sessions
        .runs()
        .try_acquire("s-race", "run-race")
        .unwrap();
    let shell = ctx.shell_kind.unwrap();
    runtime
        .sessions
        .runs()
        .set_running_approval_context("s-race", "run-race", ctx);

    let wait_fut = broker.request_approval(
        make_exec_request_with_remember("s-race", "call-race", shell),
        cancel.cancel_token(),
    );

    let barrier = Arc::new(tokio::sync::Barrier::new(8));
    let mut join_set = tokio::task::JoinSet::new();
    for idx in 0..8 {
        let rt = Arc::clone(&runtime);
        let bar = Arc::clone(&barrier);
        let is_remember = idx % 2 == 0;
        join_set.spawn(async move {
            bar.wait().await;
            let decision = if is_remember {
                ApprovalDecisionDto::ApproveAndRemember {
                    option_id: "cmd_prefix:cargo_test".into(),
                    scope: RememberScope::Workspace,
                }
            } else {
                ApprovalDecisionDto::Deny {
                    feedback: Some("用户并发拒绝".into()),
                }
            };
            let ack = rt
                .resolve_approval(ResolveApprovalInput {
                    session_id: "s-race".into(),
                    run_id: "run-race".into(),
                    tool_use_id: "call-race".into(),
                    decision,
                })
                .await
                .unwrap();
            (is_remember, ack.resolved)
        });
    }

    let mut winners = Vec::new();
    while let Some(res) = join_set.join_next().await {
        let (is_remember, resolved) = res.unwrap();
        if resolved {
            winners.push(is_remember);
        }
    }
    assert_eq!(winners.len(), 1, "并发 resolve_approval 仅允许 1 条胜出");
    let final_dec = wait_fut.await.unwrap();
    if winners[0] {
        assert_eq!(final_dec, ApprovalDecision::Approve);
        assert!(
            runtime
                .get_security_policy()
                .workspace_trust
                .contains_key(&canonical)
        );
    } else {
        assert_eq!(
            final_dec,
            ApprovalDecision::Deny {
                reason: Some("用户并发拒绝".into())
            }
        );
        assert!(runtime.get_security_policy().workspace_trust.is_empty());
    }

    runtime.sessions.runs().release("s-race", "run-race");
}

#[tokio::test]
async fn resolve_approval_workspace_and_save_security_policy_interleave_safely_without_lost_trust()
{
    let dir = TempTestDir::new("interleave");
    let (canonical, _ext_dir, ctx) = make_workspace_context(&dir);
    let runtime = Arc::new(build_test_runtime(
        &dir,
        Arc::new(MapCredentials::default()),
    ));
    let (cancel, broker) = runtime
        .sessions
        .runs()
        .try_acquire("s-int", "run-int")
        .unwrap();
    let shell = ctx.shell_kind.unwrap();
    runtime
        .sessions
        .runs()
        .set_running_approval_context("s-int", "run-int", ctx);

    let _wait = broker.request_approval(
        make_exec_request_with_remember("s-int", "call-int", shell),
        cancel.cancel_token(),
    );

    // 持有 policy_write_lock 期间排队 save_security_policy，验证后写持锁重读不会覆盖刚记住的 workspaceTrust。
    let rt_a = Arc::clone(&runtime);
    let rt_b = Arc::clone(&runtime);
    let (res_a, res_b) = tokio::join!(
        rt_a.resolve_approval(ResolveApprovalInput {
            session_id: "s-int".into(),
            run_id: "run-int".into(),
            tool_use_id: "call-int".into(),
            decision: ApprovalDecisionDto::ApproveAndRemember {
                option_id: "cmd_prefix:cargo_test".into(),
                scope: RememberScope::Workspace,
            },
        }),
        rt_b.save_security_policy(SaveSecurityPolicyInput {
            default_mode: ApprovalMode::ReadOnly,
            protected_paths: vec!["**/.env".to_owned()],
        })
    );
    assert!(res_a.unwrap().resolved);
    let saved_dto = res_b.unwrap();
    assert_eq!(saved_dto.default_mode, ApprovalMode::ReadOnly);

    // 不论哪个任务先拿到 policy_write_lock，最终盘面必须同时包含 defaultMode=ReadOnly 且 workspaceTrust 仍保留（不丢失写入）！
    let final_policy = runtime.get_security_policy();
    assert_eq!(final_policy.default_mode, ApprovalMode::ReadOnly);
    assert!(
        final_policy.workspace_trust.contains_key(&canonical),
        "save_security_policy 不得覆盖并发写入的 workspaceTrust"
    );

    // 再通过 revoke_workspace_trust 收回授权。
    let revoked = runtime
        .revoke_workspace_trust(RevokeWorkspaceTrustInput {
            workspace_key: canonical.clone(),
            target: RevokeTrustTargetDto::All,
        })
        .await
        .unwrap();
    assert!(revoked.workspace_trust.is_empty());

    runtime.sessions.runs().release("s-int", "run-int");
}

#[tokio::test]
async fn set_session_approval_mode_and_slot_exclusion_behavior() {
    let dir = TempTestDir::new("mode-ops");
    let runtime = build_test_runtime(&dir, Arc::new(MapCredentials::default()));
    runtime
        .storage()
        .create_session(agent_core::SessionRecord {
            id: "s-mode".into(),
            title: "模式测试".into(),
            model: None,
            workspace_root: None,
            approval_mode: ApprovalMode::AutoEdit,
            preset_id: None,
            created_at_ms: 1000,
            updated_at_ms: 2000,
        })
        .await
        .unwrap();

    let updated = runtime
        .set_session_approval_mode(SetSessionApprovalModeInput {
            session_id: "s-mode".into(),
            approval_mode: ApprovalMode::FullAuto,
        })
        .await
        .unwrap();
    assert_eq!(updated.approval_mode, ApprovalMode::FullAuto);
    assert_eq!(
        updated.updated_at_ms, 2000,
        "切换权限模式不得修改 updatedAtMs"
    );

    // 活跃槽位中禁止修改权限模式。
    let (_cancel, _broker) = runtime
        .sessions
        .runs()
        .try_acquire("s-mode", "run-mode-1")
        .unwrap();
    let busy_err = runtime
        .set_session_approval_mode(SetSessionApprovalModeInput {
            session_id: "s-mode".into(),
            approval_mode: ApprovalMode::ReadOnly,
        })
        .await
        .unwrap_err();
    assert_eq!(busy_err.code, IpcErrorCode::RunAlreadyActive);
    runtime.sessions.runs().release("s-mode", "run-mode-1");

    // 非 Running 独占槽位（Compacting）上 skip_retry_wait 必须返回 false，has_active_slot 返回 true。
    {
        let _compact = runtime
            .sessions
            .runs()
            .acquire_compacting("s-mode", "cmp-1")
            .unwrap();
        assert!(runtime.sessions.runs().has_active_slot("s-mode"));
        assert!(!runtime.sessions.runs().skip_retry_wait("s-mode", None));
        assert!(
            !runtime
                .sessions
                .runs()
                .skip_retry_wait("s-mode", Some("cmp-1"))
        );
    }
    assert!(!runtime.sessions.runs().has_active_slot("s-mode"));

    // RunTerminalGuard drop 兜底仍保持 slot 释放与唯一终止事件。
    let (sink, events) = collect_channel();
    {
        let (_cancel, _broker) = runtime
            .sessions
            .runs()
            .try_acquire("s-drop", "run-drop")
            .unwrap();
        let emitter = Arc::new(StreamEmitter::new("s-drop".into(), "run-drop".into(), sink));
        let _guard = RunTerminalGuard::new(
            Arc::clone(runtime.sessions.runs()),
            "s-drop".into(),
            "run-drop".into(),
            emitter,
        );
    }
    let recorded = events.lock().unwrap();
    assert_eq!(recorded.len(), 1);
    assert!(matches!(
        recorded[0].event,
        ChatStreamEvent::RunFinished {
            outcome: RunFinishedOutcomeDto::Failed,
            usage: TokenUsageDto {
                input_tokens: 0,
                output_tokens: 0,
                ..
            },
            ..
        }
    ));
}

#[tokio::test]
async fn resolve_approval_workspace_rolls_back_only_new_delta_if_broker_wake_fails() {
    let dir = TempTestDir::new("wake-fail-rollback");
    let (canonical, _ext_dir, ctx) = make_workspace_context(&dir);
    let runtime = Arc::new(build_test_runtime(
        &dir,
        Arc::new(MapCredentials::default()),
    ));

    // 先保存一个非默认的 defaultMode 与 protectedPaths 确认回滚不会抹除既有或并发配置。
    runtime
        .save_security_policy(SaveSecurityPolicyInput {
            default_mode: ApprovalMode::AutoEdit,
            protected_paths: vec!["**/.env".to_owned()],
        })
        .await
        .unwrap();

    let (cancel, broker) = runtime
        .sessions
        .runs()
        .try_acquire("s-rb", "run-rb")
        .unwrap();
    let shell = ctx.shell_kind.unwrap();
    runtime
        .sessions
        .runs()
        .set_running_approval_context("s-rb", "run-rb", ctx);
    let _wait = broker.request_approval(
        make_exec_request_with_remember("s-rb", "call-rb", shell),
        cancel.cancel_token(),
    );

    // 占住 policy_write_lock 令 resolve_approval 在查完 pending 后、加写锁前挂起；
    // 随后提前在 broker 消费掉该挂起槽位并放行写锁 -> resolve_approval 写盘后发现 resolved=false 必须精确回滚该新增条目。
    let write_guard = runtime.config.lock_policy_write().await;
    let rt_c = Arc::clone(&runtime);
    let resolve_task = tokio::spawn(async move {
        rt_c.resolve_approval(ResolveApprovalInput {
            session_id: "s-rb".into(),
            run_id: "run-rb".into(),
            tool_use_id: "call-rb".into(),
            decision: ApprovalDecisionDto::ApproveAndRemember {
                option_id: "cmd_prefix:cargo_test".into(),
                scope: RememberScope::Workspace,
            },
        })
        .await
    });
    tokio::task::yield_now().await;
    assert!(broker.resolve_for("s-rb", "call-rb", ApprovalDecision::Approve));
    drop(write_guard);

    let ack = resolve_task.await.unwrap().unwrap();
    assert!(!ack.resolved);
    let policy_after = runtime.get_security_policy();
    assert!(
        !policy_after.workspace_trust.contains_key(&canonical),
        "唤醒失败后必须精确回滚本次新增的 workspaceTrust 条目"
    );
    assert_eq!(policy_after.protected_paths, vec!["**/.env"]);

    runtime.sessions.runs().release("s-rb", "run-rb");
}

#[tokio::test]
async fn concurrent_workspace_remember_cancel_never_clobbers_other_sessions_trust() {
    let dir = TempTestDir::new("concurrent-ws-trust");
    let (canonical, _ext_dir, ctx1) = make_workspace_context(&dir);
    let ctx2 = ctx1.clone();
    let runtime = Arc::new(build_test_runtime(
        &dir,
        Arc::new(MapCredentials::default()),
    ));
    let shell = ctx1.shell_kind.unwrap();

    let (cancel1, broker1) = runtime
        .sessions
        .runs()
        .try_acquire("s-c1", "run-c1")
        .unwrap();
    runtime
        .sessions
        .runs()
        .set_running_approval_context("s-c1", "run-c1", ctx1);
    let _w1 = broker1.request_approval(
        make_exec_request_with_remember("s-c1", "call-c1", shell),
        cancel1.cancel_token(),
    );

    let (cancel2, broker2) = runtime
        .sessions
        .runs()
        .try_acquire("s-c2", "run-c2")
        .unwrap();
    runtime
        .sessions
        .runs()
        .set_running_approval_context("s-c2", "run-c2", ctx2);
    let wait2 = broker2.request_approval(
        make_exec_request_with_remember("s-c2", "call-c2", shell),
        cancel2.cancel_token(),
    );

    // 占住 policy_write_lock 后先失效 s-1 槽位，再并发发起 s-1（Workspace）与 s-2（Workspace）：
    // s-1 必须在持锁临界区内回滚并释放写锁，随后 s-2 仍正常写入并持久化，不得被 s-1 误抹除。
    let gate = runtime.config.lock_policy_write().await;
    let rt1 = Arc::clone(&runtime);
    let t1 = tokio::spawn(async move {
        rt1.resolve_approval(ResolveApprovalInput {
            session_id: "s-c1".into(),
            run_id: "run-c1".into(),
            tool_use_id: "call-c1".into(),
            decision: ApprovalDecisionDto::ApproveAndRemember {
                option_id: "cmd_prefix:cargo_test".into(),
                scope: RememberScope::Workspace,
            },
        })
        .await
    });
    tokio::task::yield_now().await;
    assert!(broker1.resolve_for("s-c1", "call-c1", ApprovalDecision::Approve));

    let rt2 = Arc::clone(&runtime);
    let t2 = tokio::spawn(async move {
        rt2.resolve_approval(ResolveApprovalInput {
            session_id: "s-c2".into(),
            run_id: "run-c2".into(),
            tool_use_id: "call-c2".into(),
            decision: ApprovalDecisionDto::ApproveAndRemember {
                option_id: "cmd_prefix:cargo_test".into(),
                scope: RememberScope::Workspace,
            },
        })
        .await
    });
    tokio::task::yield_now().await;
    drop(gate);

    let ack1 = t1.await.unwrap().unwrap();
    let ack2 = t2.await.unwrap().unwrap();
    assert!(!ack1.resolved);
    assert!(ack2.resolved);
    assert_eq!(wait2.await, Ok(ApprovalDecision::Approve));

    let persisted =
        crate::policy_config::load_policy_config_or_default(runtime.config.policy_path());
    let entry = persisted
        .workspace_trust
        .get(&canonical)
        .expect("s-2 已成功确认保存，s-1 回滚绝不得抹除该工作区信任");
    assert_eq!(entry.command_prefixes.len(), 1);
    assert_eq!(
        runtime
            .get_security_policy()
            .workspace_trust
            .get(&canonical),
        Some(entry)
    );

    // 并发交错执行 revoke_workspace_trust 与另一条 resolve_approval(Workspace)，确认全序一致性且不死锁。
    let (cancel3, broker3) = runtime
        .sessions
        .runs()
        .try_acquire("s-c3", "run-c3")
        .unwrap();
    let (_, _, ctx3) = make_workspace_context(&dir);
    runtime
        .sessions
        .runs()
        .set_running_approval_context("s-c3", "run-c3", ctx3);
    let _w3 = broker3.request_approval(
        make_exec_request_with_remember("s-c3", "call-c3", shell),
        cancel3.cancel_token(),
    );
    let rt_res = Arc::clone(&runtime);
    let rt_rev = Arc::clone(&runtime);
    let ws_rev = canonical.clone();
    let (r_res, r_rev) = tokio::join!(
        rt_res.resolve_approval(ResolveApprovalInput {
            session_id: "s-c3".into(),
            run_id: "run-c3".into(),
            tool_use_id: "call-c3".into(),
            decision: ApprovalDecisionDto::ApproveAndRemember {
                option_id: "cmd_prefix:cargo_test".into(),
                scope: RememberScope::Workspace,
            },
        }),
        rt_rev.revoke_workspace_trust(RevokeWorkspaceTrustInput {
            workspace_key: ws_rev,
            target: RevokeTrustTargetDto::All,
        }),
    );
    assert!(r_res.unwrap().resolved);
    assert!(r_rev.is_ok());

    runtime.sessions.runs().release("s-c1", "run-c1");
    runtime.sessions.runs().release("s-c2", "run-c2");
    runtime.sessions.runs().release("s-c3", "run-c3");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn set_workspace_content_trust_reads_snapshot_inside_write_lock_barrier() {
    let dir = TempTestDir::new("content-trust-write-lock-barrier");
    let (canonical, _ext_dir, ctx) = make_workspace_context(&dir);
    let runtime = Arc::new(build_test_runtime(
        &dir,
        Arc::new(MapCredentials::default()),
    ));
    let shell = ctx.shell_kind.unwrap();

    let (cancel, broker) = runtime
        .sessions
        .runs()
        .try_acquire("s-ct-lock", "run-ct-lock")
        .unwrap();
    runtime
        .sessions
        .runs()
        .set_running_approval_context("s-ct-lock", "run-ct-lock", ctx);
    let wait = broker.request_approval(
        make_exec_request_with_remember("s-ct-lock", "call-ct-lock", shell),
        cancel.cancel_token(),
    );

    // 先占住 policy_write_lock 并派发 set_workspace_content_trust，使其在锁外完成路径规范化并阻塞在写锁前；
    // 随后在仍持有写锁时写入一条已有工具授权，再并发派发 resolve_approval(Workspace) 与 save_security_policy。
    // 若 set_workspace_content_trust 在取锁前读取过过期快照，放锁后必定覆写丢失 pre_lock_tool 或并发写入项。
    let gate = runtime.config.lock_policy_write().await;

    let rt_trust = Arc::clone(&runtime);
    let ws_for_trust = canonical.clone();
    let t_trust = tokio::spawn(async move {
        rt_trust
            .set_workspace_content_trust(SetWorkspaceContentTrustInput {
                workspace_root: ws_for_trust,
                decision: WorkspaceContentTrustDto::Trusted,
            })
            .await
    });
    tokio::time::sleep(std::time::Duration::from_millis(30)).await;

    let mut pre_policy = runtime.config.policy_snapshot();
    pre_policy
        .apply_remember_payload(
            &canonical,
            &RememberPayload::Tool {
                tool_name: "pre_lock_tool".into(),
            },
        )
        .unwrap();
    runtime
        .config
        .persist_policy(&gate, pre_policy)
        .await
        .unwrap();

    let rt_approve = Arc::clone(&runtime);
    let t_approve = tokio::spawn(async move {
        rt_approve
            .resolve_approval(ResolveApprovalInput {
                session_id: "s-ct-lock".into(),
                run_id: "run-ct-lock".into(),
                tool_use_id: "call-ct-lock".into(),
                decision: ApprovalDecisionDto::ApproveAndRemember {
                    option_id: "cmd_prefix:cargo_test".into(),
                    scope: RememberScope::Workspace,
                },
            })
            .await
    });

    let rt_save = Arc::clone(&runtime);
    let t_save = tokio::spawn(async move {
        rt_save
            .save_security_policy(SaveSecurityPolicyInput {
                default_mode: ApprovalMode::ReadOnly,
                protected_paths: vec!["**/.env".into(), "**/*.barrier-secret".into()],
            })
            .await
    });

    tokio::task::yield_now().await;
    drop(gate);

    assert!(t_trust.await.unwrap().is_ok());
    assert!(t_approve.await.unwrap().unwrap().resolved);
    assert!(t_save.await.unwrap().is_ok());
    assert_eq!(wait.await.unwrap(), ApprovalDecision::Approve);

    let mem = runtime.get_security_policy();
    let disk = load_policy_config_or_default(runtime.config.policy_path());
    assert_eq!(mem.default_mode, ApprovalMode::ReadOnly);
    assert_eq!(disk.default_mode, ApprovalMode::ReadOnly);
    assert_eq!(disk.protected_paths, vec!["**/.env", "**/*.barrier-secret"]);
    for entry in [
        mem.workspace_trust
            .get(&canonical)
            .expect("内存策略缺少工作区条目"),
        disk.find_workspace_trust(&canonical)
            .expect("磁盘 policy.json 缺少工作区条目"),
    ] {
        assert_eq!(entry.content_trust, Some(WorkspaceContentTrustDto::Trusted));
        assert_eq!(entry.allowed_tools, vec!["pre_lock_tool"]);
        assert_eq!(entry.command_prefixes.len(), 1);
        assert_eq!(
            entry.command_prefixes[0].prefix,
            vec!["cargo".to_owned(), "test".to_owned()]
        );
    }

    runtime.sessions.runs().release("s-ct-lock", "run-ct-lock");
}
