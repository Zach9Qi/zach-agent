//! 进程内内存会话存储实现 `InMemoryStorage`（用于无磁盘测试隔离与默认占位）。

use std::collections::HashMap;
use std::sync::{Arc, RwLock};

use agent_core::{BoxFuture, CoreError, SessionRecord, Storage, StoredMessage, TraceEntry};

#[derive(Debug, Default)]
struct InMemoryStoreInner {
    sessions: HashMap<String, SessionRecord>,
    messages: HashMap<String, Vec<StoredMessage>>,
    traces: HashMap<String, Vec<TraceEntry>>,
}

/// 进程内权威会话存储：实现 `agent_core::Storage`，完整保存 IR 历史与 `ReasoningOpaque`。
///
/// 生产环境由 `lib.rs` 装配 SQLite 存储插件，测试环境可直接使用本内存实现隔离磁盘。
#[derive(Debug, Clone, Default)]
pub struct InMemoryStorage {
    inner: Arc<RwLock<InMemoryStoreInner>>,
}

impl InMemoryStorage {
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }
}

fn validate_non_empty_id(field: &str, value: &str) -> Result<(), CoreError> {
    if value.trim().is_empty() {
        return Err(CoreError::InvalidInput {
            message: format!("{field} 不能为空"),
        });
    }
    Ok(())
}

fn validate_optional_workspace_root(workspace_root: Option<&str>) -> Result<(), CoreError> {
    if let Some(ws) = workspace_root
        && (ws.trim().is_empty() || ws.contains('\0'))
    {
        return Err(CoreError::InvalidInput {
            message: "workspace_root 不能为空或包含空字符 (\\0)".into(),
        });
    }
    Ok(())
}

impl Storage for InMemoryStorage {
    fn create_session(&self, session: SessionRecord) -> BoxFuture<'_, Result<(), CoreError>> {
        Box::pin(async move {
            validate_non_empty_id("session.id", &session.id)?;
            validate_optional_workspace_root(session.workspace_root.as_deref())?;
            let mut guard = self
                .inner
                .write()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            if guard.sessions.contains_key(&session.id) {
                return Err(CoreError::Storage {
                    message: format!("会话 `{}` 已存在", session.id),
                });
            }
            let id = session.id.clone();
            guard.sessions.insert(id.clone(), session);
            guard.messages.entry(id.clone()).or_default();
            guard.traces.entry(id).or_default();
            Ok(())
        })
    }

    fn get_session<'a>(
        &'a self,
        session_id: &'a str,
    ) -> BoxFuture<'a, Result<Option<SessionRecord>, CoreError>> {
        Box::pin(async move {
            validate_non_empty_id("session_id", session_id)?;
            let guard = self
                .inner
                .read()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            Ok(guard.sessions.get(session_id).cloned())
        })
    }

    fn list_sessions(&self) -> BoxFuture<'_, Result<Vec<SessionRecord>, CoreError>> {
        Box::pin(async move {
            let guard = self
                .inner
                .read()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            let mut list: Vec<SessionRecord> = guard.sessions.values().cloned().collect();
            list.sort_by(|a, b| {
                b.updated_at_ms
                    .cmp(&a.updated_at_ms)
                    .then(b.created_at_ms.cmp(&a.created_at_ms))
                    .then(a.id.cmp(&b.id))
            });
            Ok(list)
        })
    }

    fn append_messages<'a>(
        &'a self,
        session_id: &'a str,
        messages: &'a [StoredMessage],
    ) -> BoxFuture<'a, Result<(), CoreError>> {
        Box::pin(async move {
            validate_non_empty_id("session_id", session_id)?;
            if messages.is_empty() {
                return Ok(());
            }
            let mut guard = self
                .inner
                .write()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            if !guard.sessions.contains_key(session_id) {
                return Err(CoreError::Storage {
                    message: format!("会话 `{session_id}` 不存在"),
                });
            }
            let mut max_ts = i64::MIN;
            for msg in messages {
                if msg.session_id != session_id {
                    return Err(CoreError::InvalidInput {
                        message: format!(
                            "消息所属会话 `{}` 与目标会话 `{session_id}` 不一致",
                            msg.session_id
                        ),
                    });
                }
                max_ts = max_ts.max(msg.created_at_ms);
            }
            guard
                .messages
                .entry(session_id.to_owned())
                .or_default()
                .extend(messages.iter().cloned());
            if let Some(session) = guard.sessions.get_mut(session_id) {
                session.updated_at_ms = session.updated_at_ms.max(max_ts);
            }
            Ok(())
        })
    }

    fn load_messages<'a>(
        &'a self,
        session_id: &'a str,
    ) -> BoxFuture<'a, Result<Vec<StoredMessage>, CoreError>> {
        Box::pin(async move {
            validate_non_empty_id("session_id", session_id)?;
            let guard = self
                .inner
                .read()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            let mut list = guard.messages.get(session_id).cloned().unwrap_or_default();
            list.sort_by_key(|m| m.seq);
            Ok(list)
        })
    }

    fn append_traces<'a>(
        &'a self,
        session_id: &'a str,
        entries: &'a [TraceEntry],
    ) -> BoxFuture<'a, Result<(), CoreError>> {
        Box::pin(async move {
            validate_non_empty_id("session_id", session_id)?;
            if entries.is_empty() {
                return Ok(());
            }
            let mut guard = self
                .inner
                .write()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            if !guard.sessions.contains_key(session_id) {
                return Err(CoreError::Storage {
                    message: format!("会话 `{session_id}` 不存在"),
                });
            }
            guard
                .traces
                .entry(session_id.to_owned())
                .or_default()
                .extend(entries.iter().cloned());
            Ok(())
        })
    }

    fn load_traces<'a>(
        &'a self,
        session_id: &'a str,
    ) -> BoxFuture<'a, Result<Vec<TraceEntry>, CoreError>> {
        Box::pin(async move {
            validate_non_empty_id("session_id", session_id)?;
            let guard = self
                .inner
                .read()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            Ok(guard.traces.get(session_id).cloned().unwrap_or_default())
        })
    }

    fn rename_session<'a>(
        &'a self,
        session_id: &'a str,
        title: &'a str,
    ) -> BoxFuture<'a, Result<Option<SessionRecord>, CoreError>> {
        Box::pin(async move {
            validate_non_empty_id("session_id", session_id)?;
            validate_non_empty_id("title", title)?;
            let mut guard = self
                .inner
                .write()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            let Some(record) = guard.sessions.get_mut(session_id) else {
                return Ok(None);
            };
            record.title = title.to_owned();
            Ok(Some(record.clone()))
        })
    }

    fn update_session_workspace<'a>(
        &'a self,
        session_id: &'a str,
        workspace_root: Option<&'a str>,
    ) -> BoxFuture<'a, Result<Option<SessionRecord>, CoreError>> {
        Box::pin(async move {
            validate_non_empty_id("session_id", session_id)?;
            validate_optional_workspace_root(workspace_root)?;
            let mut guard = self
                .inner
                .write()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            let Some(record) = guard.sessions.get_mut(session_id) else {
                return Ok(None);
            };
            record.workspace_root = workspace_root.map(str::to_owned);
            Ok(Some(record.clone()))
        })
    }

    fn delete_session<'a>(&'a self, session_id: &'a str) -> BoxFuture<'a, Result<bool, CoreError>> {
        Box::pin(async move {
            validate_non_empty_id("session_id", session_id)?;
            let mut guard = self
                .inner
                .write()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            let removed = guard.sessions.remove(session_id).is_some();
            guard.messages.remove(session_id);
            guard.traces.remove(session_id);
            Ok(removed)
        })
    }
}
