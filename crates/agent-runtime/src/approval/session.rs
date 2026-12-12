//! 运行期会话级“记住”信任存储 `SessionTrust` 与跨作用域实时只读视图 `RuntimeTrustView`（ADR-0028 第 3、4 节）。
//!
//! 边界不变量：
//! - 严禁硬编码任何内置工具名或旧规则常量（`G-11`）；
//! - `SessionTrust` 仅存内存，按 `(session_id, canonical_workspace_root)` 严格隔离，
//!   并于会话删除、`rewind_session`、`set_session_workspace`、`set_terminal_shell` 变更有效 Shell 或保存策略时即时失效；
//! - `RuntimeTrustView` 实现 `approval_policy::TrustLookup`，先查内存 `SessionTrust` 再查最新工作区持久信任 `WorkspaceTrust`，
//!   使同轮内刚确认的“记住”授权在下一步工具调用立即生效而不放松本回合已冻结的 `ApprovalMode` 与 `protectedPaths`。

use std::collections::{HashMap, HashSet};
use std::path::Path;
use std::sync::{Arc, Mutex, RwLock};

use agent_core::{PathAccessKind, RememberPayload, ShellKind, lock_unpoisoned, read_unpoisoned};
use approval_policy::TrustLookup;
use command_guard::{ShellSyntax, extract_safe_command_prefix};
use workspace_sandbox::{is_forbidden_remember_directory, is_path_within_directory};

use crate::dto::{CommandPrefixRuleDto, IpcError, WorkspaceExtraDirDto};
use crate::policy_config::{
    PersistentPolicyConfig, normalize_trust_path_key, trust_paths_equivalent,
};

const fn shell_kind_to_syntax(kind: ShellKind) -> ShellSyntax {
    if kind.is_powershell() {
        ShellSyntax::PowerShell
    } else {
        ShellSyntax::Posix
    }
}

fn workspace_scope_matches(bucket_ws: Option<&str>, query_ws: Option<&str>) -> bool {
    match (bucket_ws, query_ws) {
        (None, None) => true,
        (Some(lhs), Some(rhs)) => trust_paths_equivalent(lhs, rhs),
        _ => false,
    }
}

fn validate_command_prefix_payload(
    shell: ShellKind,
    raw_prefix: &[String],
    expected_shell_kind: Option<ShellKind>,
) -> Result<CommandPrefixRuleDto, IpcError> {
    if expected_shell_kind != Some(shell) {
        return Err(IpcError::invalid_input(
            "命令前缀记住授权的 Shell 与本轮生效终端 Shell 不一致",
        ));
    }
    if raw_prefix.is_empty() || raw_prefix.len() > 2 {
        return Err(IpcError::invalid_input("命令前缀必须包含 1 到 2 个词元"));
    }
    for token in raw_prefix {
        if token.contains('\0')
            || token.chars().any(char::is_control)
            || token.is_empty()
            || token.chars().any(char::is_whitespace)
        {
            return Err(IpcError::invalid_input("命令前缀包含非法词元"));
        }
    }
    let synthetic = raw_prefix.join(" ");
    let Some(canonical) = extract_safe_command_prefix(&synthetic, shell_kind_to_syntax(shell))
    else {
        return Err(IpcError::invalid_input(format!(
            "命令前缀 `{synthetic}` 不满足保守安全前缀规则，禁止写入会话记忆"
        )));
    };
    if canonical.len() != raw_prefix.len()
        || canonical[0] != raw_prefix[0].to_ascii_lowercase()
        || (canonical.len() == 2 && canonical[1] != raw_prefix[1])
    {
        return Err(IpcError::invalid_input(format!(
            "命令前缀 `{synthetic}` 包含非规范词元，禁止写入会话记忆"
        )));
    }
    Ok(CommandPrefixRuleDto {
        shell,
        prefix: canonical,
    })
}

fn validate_tool_name_payload(raw: &str) -> Result<String, IpcError> {
    if raw.contains('\0') || raw.chars().any(char::is_control) {
        return Err(IpcError::invalid_input("工具名不能包含控制字符或空字节"));
    }
    let trimmed = raw.trim();
    if trimmed.is_empty() || trimmed.chars().any(char::is_whitespace) {
        return Err(IpcError::invalid_input("工具名格式无效"));
    }
    Ok(trimmed.to_owned())
}

#[derive(Debug, Default)]
struct SessionTrustBucket {
    canonical_workspace_root: Option<String>,
    command_prefixes: Vec<CommandPrefixRuleDto>,
    extra_dirs: Vec<WorkspaceExtraDirDto>,
    allowed_tools: HashSet<String>,
}

/// 单次会话信任写入的精确回滚凭据（仅在唤醒审批任务失败时撤销本次变更）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SessionTrustDelta {
    Noop,
    InsertedCommandPrefix {
        session_id: String,
        rule: CommandPrefixRuleDto,
    },
    InsertedExtraDir {
        session_id: String,
        canonical_dir: String,
    },
    UpgradedExtraDirToWrite {
        session_id: String,
        canonical_dir: String,
    },
    InsertedAllowedTool {
        session_id: String,
        tool_name: String,
    },
}

/// 进程内存中的会话级“记住”信任存储（仅作用于当前会话且按工作区隔离）。
#[derive(Debug, Default)]
pub struct SessionTrust {
    buckets: Mutex<HashMap<String, SessionTrustBucket>>,
}

impl SessionTrust {
    /// 创建空的会话级信任存储。
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// 校验并写入单条会话级记住授权载荷，返回精确回滚凭据。
    pub fn apply_remember_payload(
        &self,
        session_id: &str,
        canonical_workspace_root: Option<&str>,
        expected_shell_kind: Option<ShellKind>,
        protected_paths: &[String],
        payload: &RememberPayload,
    ) -> Result<SessionTrustDelta, IpcError> {
        if session_id.trim().is_empty() {
            return Err(IpcError::invalid_input("sessionId 不能为空"));
        }
        let norm_ws = canonical_workspace_root
            .map(normalize_trust_path_key)
            .transpose()?;

        // 在持锁前完成所有纯校验与路径判别，减小临界区长度。
        enum PreparedGrant {
            Command(CommandPrefixRuleDto),
            ExternalDir(WorkspaceExtraDirDto),
            Tool(String),
        }

        let grant = match payload {
            RememberPayload::CommandPrefix { shell, prefix } => PreparedGrant::Command(
                validate_command_prefix_payload(*shell, prefix, expected_shell_kind)?,
            ),
            RememberPayload::ExternalDirectory {
                canonical_dir,
                access,
            } => {
                let raw_dir = canonical_dir.to_string_lossy();
                let norm_dir = normalize_trust_path_key(&raw_dir)?;
                if is_forbidden_remember_directory(canonical_dir, protected_paths)
                    || is_forbidden_remember_directory(Path::new(&norm_dir), protected_paths)
                {
                    return Err(IpcError::invalid_input(format!(
                        "禁止将根目录、系统目录、用户家目录或受保护路径 `{norm_dir}` 加入会话记忆目录"
                    )));
                }
                PreparedGrant::ExternalDir(WorkspaceExtraDirDto {
                    canonical_dir: norm_dir,
                    access: *access,
                })
            }
            RememberPayload::Tool { tool_name } => {
                PreparedGrant::Tool(validate_tool_name_payload(tool_name)?)
            }
        };

        let mut guard = lock_unpoisoned(&self.buckets);
        let bucket = guard.entry(session_id.to_owned()).or_default();
        if !workspace_scope_matches(
            bucket.canonical_workspace_root.as_deref(),
            norm_ws.as_deref(),
        ) {
            *bucket = SessionTrustBucket {
                canonical_workspace_root: norm_ws,
                ..SessionTrustBucket::default()
            };
        } else {
            bucket.canonical_workspace_root = norm_ws;
        }

        let delta = match grant {
            PreparedGrant::Command(rule) => {
                if bucket.command_prefixes.contains(&rule) {
                    SessionTrustDelta::Noop
                } else {
                    bucket.command_prefixes.push(rule.clone());
                    SessionTrustDelta::InsertedCommandPrefix {
                        session_id: session_id.to_owned(),
                        rule,
                    }
                }
            }
            PreparedGrant::ExternalDir(incoming) => {
                if let Some(existing) = bucket.extra_dirs.iter_mut().find(|item| {
                    trust_paths_equivalent(&item.canonical_dir, &incoming.canonical_dir)
                }) {
                    if existing.access == PathAccessKind::Read
                        && incoming.access == PathAccessKind::Write
                    {
                        let key_dir = existing.canonical_dir.clone();
                        existing.access = PathAccessKind::Write;
                        SessionTrustDelta::UpgradedExtraDirToWrite {
                            session_id: session_id.to_owned(),
                            canonical_dir: key_dir,
                        }
                    } else {
                        SessionTrustDelta::Noop
                    }
                } else {
                    let key_dir = incoming.canonical_dir.clone();
                    bucket.extra_dirs.push(incoming);
                    SessionTrustDelta::InsertedExtraDir {
                        session_id: session_id.to_owned(),
                        canonical_dir: key_dir,
                    }
                }
            }
            PreparedGrant::Tool(tool_name) => {
                if bucket.allowed_tools.insert(tool_name.clone()) {
                    SessionTrustDelta::InsertedAllowedTool {
                        session_id: session_id.to_owned(),
                        tool_name,
                    }
                } else {
                    SessionTrustDelta::Noop
                }
            }
        };
        Ok(delta)
    }

    /// 精确回滚单次 [`Self::apply_remember_payload`] 所做的变更。
    pub fn rollback(&self, delta: SessionTrustDelta) {
        let mut guard = lock_unpoisoned(&self.buckets);
        match delta {
            SessionTrustDelta::Noop => {}
            SessionTrustDelta::InsertedCommandPrefix { session_id, rule } => {
                if let Some(bucket) = guard.get_mut(&session_id) {
                    bucket.command_prefixes.retain(|item| item != &rule);
                }
            }
            SessionTrustDelta::InsertedExtraDir {
                session_id,
                canonical_dir,
            } => {
                if let Some(bucket) = guard.get_mut(&session_id) {
                    bucket.extra_dirs.retain(|item| {
                        !trust_paths_equivalent(&item.canonical_dir, &canonical_dir)
                    });
                }
            }
            SessionTrustDelta::UpgradedExtraDirToWrite {
                session_id,
                canonical_dir,
            } => {
                if let Some(bucket) = guard.get_mut(&session_id)
                    && let Some(item) = bucket
                        .extra_dirs
                        .iter_mut()
                        .find(|item| trust_paths_equivalent(&item.canonical_dir, &canonical_dir))
                {
                    item.access = PathAccessKind::Read;
                }
            }
            SessionTrustDelta::InsertedAllowedTool {
                session_id,
                tool_name,
            } => {
                if let Some(bucket) = guard.get_mut(&session_id) {
                    bucket.allowed_tools.remove(&tool_name);
                }
            }
        }
    }

    /// 清空指定会话的全部内存信任条目。
    pub fn clear_session(&self, session_id: &str) {
        lock_unpoisoned(&self.buckets).remove(session_id);
    }

    /// 清空全部会话的内存信任条目（切换有效 Shell 或保存策略时调用）。
    pub fn clear_all(&self) {
        lock_unpoisoned(&self.buckets).clear();
    }

    /// 查询指定会话当前是否存有任意内存信任规则（主要供集成测试验证清理与隔离）。
    #[must_use]
    pub fn has_any_for_session(&self, session_id: &str) -> bool {
        let guard = lock_unpoisoned(&self.buckets);
        guard.get(session_id).is_some_and(|bucket| {
            !bucket.command_prefixes.is_empty()
                || !bucket.extra_dirs.is_empty()
                || !bucket.allowed_tools.is_empty()
        })
    }

    fn has_command_prefix(
        &self,
        session_id: &str,
        workspace_root: Option<&str>,
        shell: ShellKind,
        prefix: &[String],
    ) -> bool {
        let guard = lock_unpoisoned(&self.buckets);
        let Some(bucket) = guard.get(session_id) else {
            return false;
        };
        if !workspace_scope_matches(bucket.canonical_workspace_root.as_deref(), workspace_root) {
            return false;
        }
        bucket
            .command_prefixes
            .iter()
            .any(|rule| rule.shell == shell && rule.prefix == prefix)
    }

    fn allows_external_dir(
        &self,
        session_id: &str,
        workspace_root: Option<&str>,
        canonical_path: &Path,
        access: PathAccessKind,
        protected_paths: &[String],
    ) -> bool {
        let candidate_dirs: Vec<String> = {
            let guard = lock_unpoisoned(&self.buckets);
            let Some(bucket) = guard.get(session_id) else {
                return false;
            };
            if !workspace_scope_matches(bucket.canonical_workspace_root.as_deref(), workspace_root)
            {
                return false;
            }
            bucket
                .extra_dirs
                .iter()
                .filter(|dir| dir.access == PathAccessKind::Write || access == PathAccessKind::Read)
                .map(|dir| dir.canonical_dir.clone())
                .collect()
        };
        // 锁外执行文件系统规范路径判定，避免持锁 I/O。
        candidate_dirs.into_iter().any(|dir| {
            let dir_path = Path::new(&dir);
            !is_forbidden_remember_directory(dir_path, protected_paths)
                && is_path_within_directory(canonical_path, dir_path)
        })
    }

    fn allows_tool(&self, session_id: &str, workspace_root: Option<&str>, tool_name: &str) -> bool {
        let guard = lock_unpoisoned(&self.buckets);
        let Some(bucket) = guard.get(session_id) else {
            return false;
        };
        if !workspace_scope_matches(bucket.canonical_workspace_root.as_deref(), workspace_root) {
            return false;
        }
        bucket.allowed_tools.contains(tool_name)
    }
}

/// 绑定单轮运行时上下文的实时只读信任查询视图，使同轮内新增授权在后续步骤立即可见。
#[derive(Clone, Debug)]
pub struct RuntimeTrustView {
    session_id: String,
    canonical_workspace_root: Option<String>,
    expected_shell_kind: Option<ShellKind>,
    session_trust: Arc<SessionTrust>,
    policy: Arc<RwLock<PersistentPolicyConfig>>,
}

impl RuntimeTrustView {
    /// 构造绑定 `(session_id, canonical_workspace_root, expected_shell_kind)` 的实时只读信任视图。
    #[must_use]
    pub fn new(
        session_id: String,
        canonical_workspace_root: Option<String>,
        expected_shell_kind: Option<ShellKind>,
        session_trust: Arc<SessionTrust>,
        policy: Arc<RwLock<PersistentPolicyConfig>>,
    ) -> Self {
        Self {
            session_id,
            canonical_workspace_root,
            expected_shell_kind,
            session_trust,
            policy,
        }
    }
}

impl TrustLookup for RuntimeTrustView {
    fn has_command_prefix(&self, shell: ShellKind, prefix: &[String]) -> bool {
        if self.expected_shell_kind != Some(shell) {
            return false;
        }
        if self.session_trust.has_command_prefix(
            &self.session_id,
            self.canonical_workspace_root.as_deref(),
            shell,
            prefix,
        ) {
            return true;
        }
        let Some(ref ws_root) = self.canonical_workspace_root else {
            return false;
        };
        let policy = read_unpoisoned(&self.policy);
        let Some(entry) = policy.find_workspace_trust(ws_root) else {
            return false;
        };
        entry
            .command_prefixes
            .iter()
            .any(|rule| rule.shell == shell && rule.prefix == prefix)
    }

    fn allows_external_dir(&self, canonical_path: &Path, access: PathAccessKind) -> bool {
        let protected_paths = read_unpoisoned(&self.policy).protected_paths.clone();
        if self.session_trust.allows_external_dir(
            &self.session_id,
            self.canonical_workspace_root.as_deref(),
            canonical_path,
            access,
            &protected_paths,
        ) {
            return true;
        }
        let Some(ref ws_root) = self.canonical_workspace_root else {
            return false;
        };
        let candidate_dirs: Vec<String> = {
            let policy = read_unpoisoned(&self.policy);
            let Some(entry) = policy.find_workspace_trust(ws_root) else {
                return false;
            };
            entry
                .extra_dirs
                .iter()
                .filter(|dir| dir.access == PathAccessKind::Write || access == PathAccessKind::Read)
                .map(|dir| dir.canonical_dir.clone())
                .collect()
        };
        candidate_dirs.into_iter().any(|dir| {
            let dir_path = Path::new(&dir);
            !is_forbidden_remember_directory(dir_path, &protected_paths)
                && is_path_within_directory(canonical_path, dir_path)
        })
    }

    fn allows_tool(&self, tool_name: &str) -> bool {
        if self.session_trust.allows_tool(
            &self.session_id,
            self.canonical_workspace_root.as_deref(),
            tool_name,
        ) {
            return true;
        }
        let Some(ref ws_root) = self.canonical_workspace_root else {
            return false;
        };
        let policy = read_unpoisoned(&self.policy);
        let Some(entry) = policy.find_workspace_trust(ws_root) else {
            return false;
        };
        entry.allowed_tools.iter().any(|name| name == tool_name)
    }
}
