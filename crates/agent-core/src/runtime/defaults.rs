//! `AgentRuntime` 默认空插件实现与运行 ID、序号、用量、时间戳基础辅助函数。

use std::sync::OnceLock;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

use crate::error::CoreError;
use crate::ir::{
    ApprovalMode, AttachmentBlob, AttachmentCleanupReport, AttachmentContent, CompactionRecord,
    ContextTelemetry, FileSnapshotRecord, Message, NewAttachment, Role, SessionAttachmentRecord,
    SessionRecord, StoredMessage, TokenUsage, TraceEntry, TurnOutcomeRecord,
    validate_new_attachments,
};
use crate::spi::{
    AttachmentMessageBuilder, BoxFuture, Context, ContextInput, PreparedContext, Storage,
};

use super::TurnRequest;

/// 默认透传上下文插件：原样返回系统提示与完整历史。
#[derive(Debug, Clone, Copy, Default)]
pub struct PassThroughContext;

impl Context for PassThroughContext {
    fn prepare(&self, input: ContextInput) -> BoxFuture<'_, Result<PreparedContext, CoreError>> {
        Box::pin(std::future::ready(Ok(PreparedContext {
            system: input.system,
            messages: input.history.into_iter().map(|m| m.message).collect(),
            telemetry: ContextTelemetry::default(),
        })))
    }
}

/// 默认空操作存储插件：供尚未接入持久化后端的场景使用。
#[derive(Debug, Clone, Copy, Default)]
pub struct NoopStorage;

impl Storage for NoopStorage {
    fn create_session(&self, _session: SessionRecord) -> BoxFuture<'_, Result<(), CoreError>> {
        Box::pin(std::future::ready(Ok(())))
    }

    fn get_session<'a>(
        &'a self,
        _session_id: &'a str,
    ) -> BoxFuture<'a, Result<Option<SessionRecord>, CoreError>> {
        Box::pin(std::future::ready(Ok(None)))
    }

    fn list_sessions(&self) -> BoxFuture<'_, Result<Vec<SessionRecord>, CoreError>> {
        Box::pin(std::future::ready(Ok(Vec::new())))
    }

    fn append_messages<'a>(
        &'a self,
        _session_id: &'a str,
        _messages: &'a [StoredMessage],
    ) -> BoxFuture<'a, Result<(), CoreError>> {
        Box::pin(std::future::ready(Ok(())))
    }

    fn load_messages<'a>(
        &'a self,
        _session_id: &'a str,
    ) -> BoxFuture<'a, Result<Vec<StoredMessage>, CoreError>> {
        Box::pin(std::future::ready(Ok(Vec::new())))
    }

    fn append_traces<'a>(
        &'a self,
        _session_id: &'a str,
        _entries: &'a [TraceEntry],
    ) -> BoxFuture<'a, Result<(), CoreError>> {
        Box::pin(std::future::ready(Ok(())))
    }

    fn load_traces<'a>(
        &'a self,
        _session_id: &'a str,
    ) -> BoxFuture<'a, Result<Vec<TraceEntry>, CoreError>> {
        Box::pin(std::future::ready(Ok(Vec::new())))
    }

    fn rename_session<'a>(
        &'a self,
        _session_id: &'a str,
        _title: &'a str,
    ) -> BoxFuture<'a, Result<Option<SessionRecord>, CoreError>> {
        Box::pin(std::future::ready(Ok(None)))
    }

    fn update_session_workspace<'a>(
        &'a self,
        _session_id: &'a str,
        _workspace_root: Option<&'a str>,
    ) -> BoxFuture<'a, Result<Option<SessionRecord>, CoreError>> {
        Box::pin(std::future::ready(Ok(None)))
    }

    fn update_session_approval_mode<'a>(
        &'a self,
        _session_id: &'a str,
        _mode: ApprovalMode,
    ) -> BoxFuture<'a, Result<Option<SessionRecord>, CoreError>> {
        Box::pin(std::future::ready(Ok(None)))
    }

    fn delete_session<'a>(
        &'a self,
        _session_id: &'a str,
    ) -> BoxFuture<'a, Result<bool, CoreError>> {
        Box::pin(std::future::ready(Ok(false)))
    }

    fn record_turn_outcome<'a>(
        &'a self,
        _record: &'a TurnOutcomeRecord,
    ) -> BoxFuture<'a, Result<(), CoreError>> {
        Box::pin(std::future::ready(Ok(())))
    }

    fn load_turn_outcomes<'a>(
        &'a self,
        _session_id: &'a str,
    ) -> BoxFuture<'a, Result<Vec<TurnOutcomeRecord>, CoreError>> {
        Box::pin(std::future::ready(Ok(Vec::new())))
    }

    fn append_file_snapshots<'a>(
        &'a self,
        _session_id: &'a str,
        _snapshots: &'a [FileSnapshotRecord],
    ) -> BoxFuture<'a, Result<(), CoreError>> {
        Box::pin(std::future::ready(Ok(())))
    }

    fn load_file_snapshots_from<'a>(
        &'a self,
        _session_id: &'a str,
        _from_turn_seq: u64,
    ) -> BoxFuture<'a, Result<Vec<FileSnapshotRecord>, CoreError>> {
        Box::pin(std::future::ready(Ok(Vec::new())))
    }

    fn append_compaction<'a>(
        &'a self,
        _record: &'a CompactionRecord,
    ) -> BoxFuture<'a, Result<(), CoreError>> {
        Box::pin(std::future::ready(Ok(())))
    }

    fn load_compactions<'a>(
        &'a self,
        _session_id: &'a str,
    ) -> BoxFuture<'a, Result<Vec<CompactionRecord>, CoreError>> {
        Box::pin(std::future::ready(Ok(Vec::new())))
    }

    fn rewind_session_to<'a>(
        &'a self,
        session_id: &'a str,
        _from_seq: u64,
        _from_turn_seq: u64,
    ) -> BoxFuture<'a, Result<SessionRecord, CoreError>> {
        let message = format!("会话 `{session_id}` 不存在");
        Box::pin(std::future::ready(Err(CoreError::InvalidInput { message })))
    }

    fn persist_user_message_with_attachments<'a>(
        &'a self,
        session_id: &'a str,
        attachments: Vec<NewAttachment>,
        created_at_ms: i64,
        build_message: AttachmentMessageBuilder,
    ) -> BoxFuture<'a, Result<(StoredMessage, Vec<SessionAttachmentRecord>), CoreError>> {
        Box::pin(async move {
            if session_id.trim().is_empty() {
                return Err(CoreError::InvalidInput {
                    message: "session_id 不能为空".into(),
                });
            }
            let _validated = validate_new_attachments(&attachments)?;
            if !attachments.is_empty() {
                return Err(CoreError::Storage {
                    message: "NoopStorage 不支持持久化图片附件".into(),
                });
            }
            let message = build_message(&[]);
            if message.role != Role::User {
                return Err(CoreError::InvalidInput {
                    message: "persist_user_message_with_attachments 仅允许写入用户角色消息".into(),
                });
            }
            if crate::ir::message_contains_inline_base64(&message) {
                return Err(CoreError::InvalidInput {
                    message: "persist_user_message_with_attachments 禁止持久化内联 Base64 图片载荷"
                        .into(),
                });
            }
            Ok((
                StoredMessage {
                    id: format!("{session_id}:msg:0"),
                    session_id: session_id.to_owned(),
                    seq: 0,
                    message,
                    created_at_ms,
                },
                Vec::new(),
            ))
        })
    }

    fn list_session_attachments<'a>(
        &'a self,
        session_id: &'a str,
    ) -> BoxFuture<'a, Result<Vec<SessionAttachmentRecord>, CoreError>> {
        Box::pin(async move {
            if session_id.trim().is_empty() {
                return Err(CoreError::InvalidInput {
                    message: "session_id 不能为空".into(),
                });
            }
            Ok(Vec::new())
        })
    }

    fn load_attachment<'a>(
        &'a self,
        session_id: &'a str,
        attachment_id: &'a str,
    ) -> BoxFuture<'a, Result<Option<AttachmentContent>, CoreError>> {
        Box::pin(async move {
            if session_id.trim().is_empty() || attachment_id.trim().is_empty() {
                return Err(CoreError::InvalidInput {
                    message: "session_id 与 attachment_id 不能为空".into(),
                });
            }
            Ok(None)
        })
    }

    fn load_attachment_blob<'a>(
        &'a self,
        sha256: &'a str,
    ) -> BoxFuture<'a, Result<Option<AttachmentBlob>, CoreError>> {
        Box::pin(async move {
            if sha256.trim().is_empty() {
                return Err(CoreError::InvalidInput {
                    message: "sha256 不能为空".into(),
                });
            }
            Ok(None)
        })
    }

    fn cleanup_attachments<'a>(
        &'a self,
        _max_total_bytes: u64,
        _running_session_ids: &'a [String],
    ) -> BoxFuture<'a, Result<AttachmentCleanupReport, CoreError>> {
        Box::pin(std::future::ready(Ok(AttachmentCleanupReport::default())))
    }
}

/// 进程级单调计数，保证同一进程内缺省 `run_id` 在空入参重试等场景下不发生 Trace 主键冲突。
static RUN_ID_SEQ: AtomicU64 = AtomicU64::new(0);

/// 进程首次生成缺省 `run_id` 时固定的前缀。计数每次进程启动都从 0 开始，
/// 只靠计数会与上一个进程为同一会话、同一 `turn_seq` 写下的 `traces.id` 全局主键冲突。
static RUN_ID_NONCE: OnceLock<String> = OnceLock::new();

pub(super) fn run_id_nonce() -> &'static str {
    RUN_ID_NONCE.get_or_init(|| process_nonce(now_unix_ms(), std::process::id()))
}

/// 启动毫秒时间戳与进程号的十六进制拼接；同一毫秒内复用同一 pid 的两次启动才可能重复。
pub(super) fn process_nonce(start_ms: i64, pid: u32) -> String {
    format!("{start_ms:x}{pid:08x}")
}

pub(super) fn default_run_id(session_id: &str, turn_seq: u64, nonce: &str, seq: u64) -> String {
    format!("{session_id}:run:{turn_seq}:{nonce}-{seq}")
}

pub(super) fn resolve_run_id(requested: Option<&str>, session_id: &str, turn_seq: u64) -> String {
    match requested.map(str::trim) {
        Some(run_id) if !run_id.is_empty() => run_id.to_owned(),
        _ => {
            let seq = RUN_ID_SEQ.fetch_add(1, Ordering::Relaxed);
            default_run_id(session_id, turn_seq, run_id_nonce(), seq)
        }
    }
}

pub(super) fn validate_turn_request(request: &TurnRequest) -> Result<(), CoreError> {
    if request.session_id.trim().is_empty() {
        return Err(CoreError::InvalidInput {
            message: "session_id 不能为空".into(),
        });
    }
    if request.model.trim().is_empty() {
        return Err(CoreError::InvalidInput {
            message: "model 不能为空".into(),
        });
    }
    if request.pre_persisted_user_seq.is_some() && !request.messages.is_empty() {
        return Err(CoreError::InvalidInput {
            message: "指定 pre_persisted_user_seq 时 messages 必须为空".into(),
        });
    }
    Ok(())
}

pub(super) fn last_user_stored(messages: &[StoredMessage]) -> Option<&StoredMessage> {
    messages
        .iter()
        .rev()
        .find(|stored| stored.message.role == Role::User)
}

pub(super) fn last_user_seq(messages: &[StoredMessage]) -> Option<u64> {
    last_user_stored(messages).map(|stored| stored.seq)
}

pub(super) fn add_token_usage(lhs: TokenUsage, rhs: TokenUsage) -> TokenUsage {
    TokenUsage {
        input_tokens: lhs.input_tokens.saturating_add(rhs.input_tokens),
        output_tokens: lhs.output_tokens.saturating_add(rhs.output_tokens),
        cache_read_tokens: add_opt_u64(lhs.cache_read_tokens, rhs.cache_read_tokens),
        cache_creation_tokens: add_opt_u64(lhs.cache_creation_tokens, rhs.cache_creation_tokens),
        reasoning_tokens: add_opt_u64(lhs.reasoning_tokens, rhs.reasoning_tokens),
        total_tokens: add_opt_u64(lhs.total_tokens, rhs.total_tokens),
    }
}

fn add_opt_u64(lhs: Option<u64>, rhs: Option<u64>) -> Option<u64> {
    match (lhs, rhs) {
        (Some(a), Some(b)) => Some(a.saturating_add(b)),
        (Some(a), None) => Some(a),
        (None, Some(b)) => Some(b),
        (None, None) => None,
    }
}

pub(super) fn make_stored_batch(
    session_id: &str,
    next_seq: &mut u64,
    messages: &[Message],
) -> Vec<StoredMessage> {
    let created_at_ms = now_unix_ms();
    messages
        .iter()
        .map(|message| {
            let seq = *next_seq;
            *next_seq = next_seq.saturating_add(1);
            StoredMessage {
                id: format!("{session_id}:msg:{seq}"),
                session_id: session_id.to_owned(),
                seq,
                message: message.clone(),
                created_at_ms,
            }
        })
        .collect()
}

/// 返回当前 Unix 毫秒时间戳（时钟倒退时返回 `0`，溢出时饱和至 `i64::MAX`）。
#[must_use]
pub fn now_unix_ms() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| i64::try_from(d.as_millis()).unwrap_or(i64::MAX))
}

#[cfg(test)]
mod tests {
    use super::{default_run_id, process_nonce, resolve_run_id, run_id_nonce};

    // 进程内计数在每次启动都归零：两次启动的首个缺省 run_id 必须因进程前缀不同而不同。
    #[test]
    fn default_run_ids_differ_across_process_starts_even_when_counter_resets() {
        let first_start = default_run_id("s", 5, &process_nonce(1_733_200_000_000, 4242), 0);
        let restarted_same_pid = default_run_id("s", 5, &process_nonce(1_733_200_000_001, 4242), 0);
        let restarted_same_ms = default_run_id("s", 5, &process_nonce(1_733_200_000_000, 4243), 0);
        assert_ne!(first_start, restarted_same_pid);
        assert_ne!(first_start, restarted_same_ms);
        assert!(first_start.starts_with("s:run:5:"));
    }

    #[test]
    fn resolved_default_run_id_carries_process_nonce_and_explicit_ids_win() {
        let resolved = resolve_run_id(None, "s", 7);
        assert!(
            resolved.starts_with(&format!("s:run:7:{}-", run_id_nonce())),
            "{resolved}"
        );
        assert_ne!(resolved, resolve_run_id(Some("  "), "s", 7));
        assert_eq!(resolve_run_id(Some(" host-run "), "s", 7), "host-run");
    }
}
