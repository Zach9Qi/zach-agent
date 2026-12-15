//! 无静态规则、无风险等级的 6 步线性审批策略引擎，并实现 `agent_core::Hook::before_tool`。
//!
//! 严格按 ADR-0028 第 3 节线性管线求值：
//! 1. 硬安全基线（非法路径 / 软链逃逸 / `protectedPaths` / 7 类高危命令 / 空语句）-> `Deny`；
//! 2. 扩展 Hook 汇聚由 `agent_core::evaluate_before_tool` 负责；
//! 3. `read_only` 模式门禁（先于路径越界检查）-> 非 `ReadOnly` 能力直接 `Deny`；
//! 4. 工作区路径边界与 R/W 分离（含只读根与外目录信任）-> 越界未信任则返回 `RequireApproval`（附可记住外部目录选项）；
//! 5. 信任记忆命中（保守只读命令白名单 + `TrustLookup`）；
//! 6. 模式 × 能力最终裁决矩阵。

use std::fmt;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use agent_core::{
    ApprovalMode, ApprovalPrompt, BeforeToolCall, BoxFuture, CoreError, Hook, PathAccessKind,
    RememberOption, RememberPayload, ShellKind, ToolCapability, ToolHookDecision,
};
use command_guard::{
    ShellSyntax, extract_safe_command_prefix, inspect_command_high_risk_baseline,
    is_builtin_read_only_command,
};
use workspace_sandbox::{
    PathCheckOutcome, PathViolation, WorkspacePathValidator, canonicalize_workspace_root,
    extract_external_directory_target, find_denied_path_pattern, is_forbidden_remember_directory,
    is_path_within_directory, paths_equivalent, validate_path_without_workspace,
};

use crate::model::{PolicyConfig, PolicyError, TrustLookup};

#[derive(Debug, Clone)]
struct ValidatedPath {
    resolved_path: PathBuf,
    access: PathAccessKind,
    inside_workspace: bool,
}

/// 6 步线性审批策略引擎（不硬编码内置工具名，所有能力与参数均通过 `BeforeToolCall` 获取）。
#[derive(Clone)]
pub struct ApprovalPolicyEngine {
    path_validator: Option<WorkspacePathValidator>,
    read_only_allowed_roots: Vec<PathBuf>,
    protected_paths: Vec<String>,
    mode: ApprovalMode,
    shell_kind: Option<ShellKind>,
    trust: Arc<dyn TrustLookup>,
}

impl fmt::Debug for ApprovalPolicyEngine {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ApprovalPolicyEngine")
            .field(
                "workspace_root",
                &self.path_validator.as_ref().map(|v| v.workspace_root()),
            )
            .field("mode", &self.mode)
            .field("shell_kind", &self.shell_kind)
            .field("protected_paths", &self.protected_paths)
            .field("read_only_allowed_roots", &self.read_only_allowed_roots)
            .finish()
    }
}

impl ApprovalPolicyEngine {
    /// 构造并验证策略引擎配置（规范化绑定工作区根目录与只读授权目录）。
    pub fn new(config: PolicyConfig) -> Result<Self, PolicyError> {
        let path_validator = match config.workspace_root {
            Some(ref ws) => Some(WorkspacePathValidator::new(
                ws,
                std::iter::empty::<PathBuf>(),
            )?),
            None => None,
        };
        let mut read_only_allowed_roots = Vec::with_capacity(config.read_only_allowed_roots.len());
        for root in config.read_only_allowed_roots {
            let canonical = canonicalize_workspace_root(&root.to_string_lossy())?;
            read_only_allowed_roots.push(PathBuf::from(canonical));
        }
        Ok(Self {
            path_validator,
            read_only_allowed_roots,
            protected_paths: config.protected_paths,
            mode: config.mode,
            shell_kind: config.shell_kind,
            trust: config.trust,
        })
    }

    #[must_use]
    pub const fn mode(&self) -> ApprovalMode {
        self.mode
    }

    #[must_use]
    pub const fn shell_kind(&self) -> Option<ShellKind> {
        self.shell_kind
    }

    #[must_use]
    pub fn workspace_root(&self) -> Option<&Path> {
        self.path_validator
            .as_ref()
            .map(WorkspacePathValidator::workspace_root)
    }

    /// 按 ADR-0028 第 3 节 6 步线性求值单次工具调用。
    #[must_use]
    pub fn evaluate(&self, call: &BeforeToolCall<'_>) -> ToolHookDecision {
        // --- 步骤 1：硬安全基线（路径 + protectedPaths + 7 类高危命令 + 空语句） ---
        let validated_paths = match self.validate_paths_step1(call) {
            Ok(paths) => paths,
            Err(deny_reason) => {
                return ToolHookDecision::Deny {
                    reason: deny_reason,
                };
            }
        };

        if let Some(raw_cmd) = call.command.as_deref()
            && let Err(deny_reason) = validate_command_step1(raw_cmd, self.effective_shell_syntax())
        {
            return ToolHookDecision::Deny {
                reason: deny_reason,
            };
        }

        // --- 步骤 3：read_only 模式硬门禁（先于路径越界检查） ---
        if self.mode == ApprovalMode::ReadOnly && call.capability != ToolCapability::ReadOnly {
            return ToolHookDecision::Deny {
                reason: format!(
                    "当前处于只读模式（read_only），拒绝执行非只读工具 `{}`",
                    call.tool_name
                ),
            };
        }

        // --- 步骤 4：工作区路径边界与读写分离 ---
        let outside_paths: Vec<&ValidatedPath> = validated_paths
            .iter()
            .filter(|vp| !self.is_path_allowed_in_step4(vp))
            .collect();

        if !outside_paths.is_empty() {
            return ToolHookDecision::RequireApproval(
                self.build_external_dir_prompt(call, &outside_paths),
            );
        }

        // --- 步骤 5：信任记忆命中（先保守只读命令白名单，再查 TrustLookup） ---
        if self.hits_trust_memory_step5(call) {
            return ToolHookDecision::Allow;
        }

        // --- 步骤 6：模式 × 能力最终裁决矩阵 ---
        self.evaluate_mode_matrix_step6(call)
    }

    fn validate_paths_step1(
        &self,
        call: &BeforeToolCall<'_>,
    ) -> Result<Vec<ValidatedPath>, String> {
        let mut out = Vec::with_capacity(call.paths.len());
        for arg in &call.paths {
            match self.path_validator.as_ref() {
                Some(validator) => match validator.validate(&arg.raw_path) {
                    PathCheckOutcome::InsideWorkspace {
                        resolved_path,
                        relative_path,
                        ..
                    } => {
                        let resolved_str = resolved_path.to_string_lossy().into_owned();
                        if let Some(pattern) = find_denied_path_pattern(
                            &self.protected_paths,
                            true,
                            Some(&relative_path),
                            &resolved_str,
                        ) {
                            return Err(PathViolation::DeniedByPattern {
                                pattern: pattern.to_owned(),
                                resolved: resolved_str,
                            }
                            .reason());
                        }
                        out.push(ValidatedPath {
                            resolved_path,
                            access: arg.access,
                            inside_workspace: true,
                        });
                    }
                    PathCheckOutcome::Violation(PathViolation::OutsideWorkspace { resolved }) => {
                        if let Some(pattern) =
                            find_denied_path_pattern(&self.protected_paths, false, None, &resolved)
                        {
                            return Err(PathViolation::DeniedByPattern {
                                pattern: pattern.to_owned(),
                                resolved,
                            }
                            .reason());
                        }
                        out.push(ValidatedPath {
                            resolved_path: PathBuf::from(resolved),
                            access: arg.access,
                            inside_workspace: false,
                        });
                    }
                    PathCheckOutcome::Violation(other) => {
                        return Err(other.reason());
                    }
                },
                None => match validate_path_without_workspace(&arg.raw_path) {
                    Ok(resolved_path) => {
                        let resolved_str = resolved_path.to_string_lossy().into_owned();
                        if let Some(pattern) = find_denied_path_pattern(
                            &self.protected_paths,
                            false,
                            None,
                            &resolved_str,
                        ) {
                            return Err(PathViolation::DeniedByPattern {
                                pattern: pattern.to_owned(),
                                resolved: resolved_str,
                            }
                            .reason());
                        }
                        out.push(ValidatedPath {
                            resolved_path,
                            access: arg.access,
                            inside_workspace: false,
                        });
                    }
                    Err(violation) => return Err(violation.reason()),
                },
            }
        }
        Ok(out)
    }

    fn is_path_allowed_in_step4(&self, vp: &ValidatedPath) -> bool {
        if vp.inside_workspace {
            return true;
        }
        if vp.access == PathAccessKind::Read
            && self
                .read_only_allowed_roots
                .iter()
                .any(|root| is_path_within_directory(&vp.resolved_path, root))
        {
            return true;
        }
        self.trust.allows_external_dir(&vp.resolved_path, vp.access)
    }

    fn build_external_dir_prompt(
        &self,
        call: &BeforeToolCall<'_>,
        outside_paths: &[&ValidatedPath],
    ) -> ApprovalPrompt {
        let mut remember_candidates: Vec<(PathBuf, PathAccessKind)> = Vec::new();
        for vp in outside_paths {
            let Some(canon_dir) = extract_external_directory_target(&vp.resolved_path) else {
                continue;
            };
            if is_forbidden_remember_directory(&canon_dir, &self.protected_paths) {
                continue;
            }
            if let Some((_, existing_access)) = remember_candidates
                .iter_mut()
                .find(|(dir, _)| paths_equivalent(dir, &canon_dir))
            {
                if vp.access == PathAccessKind::Write {
                    *existing_access = PathAccessKind::Write;
                }
            } else {
                remember_candidates.push((canon_dir, vp.access));
            }
        }

        let remember_options = remember_candidates
            .into_iter()
            .enumerate()
            .map(|(idx, (canon_dir, access))| {
                let (option_prefix, action_label) = match access {
                    PathAccessKind::Read => ("ext_dir:read", "允许读取目录"),
                    PathAccessKind::Write => ("ext_dir:write", "允许读写目录"),
                };
                RememberOption {
                    option_id: format!("{option_prefix}:{idx}"),
                    label: format!("{action_label} `{}`", canon_dir.display()),
                    payload: RememberPayload::ExternalDirectory {
                        canonical_dir: canon_dir,
                        access,
                    },
                }
            })
            .collect();

        let target_list: Vec<String> = outside_paths
            .iter()
            .map(|vp| format!("`{}`", vp.resolved_path.display()))
            .collect();

        ApprovalPrompt {
            tool_use_id: call.tool_use_id.to_owned(),
            tool_name: call.tool_name.to_owned(),
            reason: format!(
                "工具 `{}` 访问工作区外路径 {}，需要人工审批",
                call.tool_name,
                target_list.join("、")
            ),
            remember_options,
        }
    }

    fn effective_shell_syntax(&self) -> ShellSyntax {
        match self.shell_kind {
            Some(kind) => shell_kind_to_syntax(kind),
            None => {
                if cfg!(windows) {
                    ShellSyntax::PowerShell
                } else {
                    ShellSyntax::Posix
                }
            }
        }
    }

    fn hits_trust_memory_step5(&self, call: &BeforeToolCall<'_>) -> bool {
        match call.capability {
            ToolCapability::ShellExec => {
                let Some(cmd_str) = call.command.as_deref() else {
                    return false;
                };
                let syntax = self.effective_shell_syntax();
                if is_builtin_read_only_command(cmd_str, syntax) {
                    return true;
                }
                if let Some(shell) = self.shell_kind
                    && let Some(prefix) = extract_safe_command_prefix(cmd_str, syntax)
                    && self.trust.has_command_prefix(shell, &prefix)
                {
                    return true;
                }
                false
            }
            ToolCapability::ExternalAction => self.trust.allows_tool(call.tool_name),
            ToolCapability::ReadOnly | ToolCapability::WorkspaceWrite => false,
        }
    }

    fn evaluate_mode_matrix_step6(&self, call: &BeforeToolCall<'_>) -> ToolHookDecision {
        match (self.mode, call.capability) {
            (ApprovalMode::FullAuto, _) => ToolHookDecision::Allow,
            (ApprovalMode::ReadOnly, ToolCapability::ReadOnly) => ToolHookDecision::Allow,
            (ApprovalMode::ReadOnly, _) => ToolHookDecision::Deny {
                reason: format!(
                    "当前处于只读模式（read_only），拒绝执行非只读工具 `{}`",
                    call.tool_name
                ),
            },
            (ApprovalMode::AutoEdit, ToolCapability::ReadOnly | ToolCapability::WorkspaceWrite) => {
                ToolHookDecision::Allow
            }
            (ApprovalMode::AutoEdit, ToolCapability::ShellExec) => {
                let remember_options = match (self.shell_kind, call.command.as_deref()) {
                    (Some(shell), Some(cmd_str)) => {
                        let syntax = shell_kind_to_syntax(shell);
                        match extract_safe_command_prefix(cmd_str, syntax) {
                            Some(prefix) => vec![RememberOption {
                                option_id: format!("cmd_prefix:{}", prefix.join("_")),
                                label: format!("总是允许 `{}` 命令", prefix.join(" ")),
                                payload: RememberPayload::CommandPrefix { shell, prefix },
                            }],
                            None => Vec::new(),
                        }
                    }
                    _ => Vec::new(),
                };
                ToolHookDecision::RequireApproval(ApprovalPrompt {
                    tool_use_id: call.tool_use_id.to_owned(),
                    tool_name: call.tool_name.to_owned(),
                    reason: format!("执行终端命令工具 `{}` 需要人工确认", call.tool_name),
                    remember_options,
                })
            }
            (ApprovalMode::AutoEdit, ToolCapability::ExternalAction) => {
                ToolHookDecision::RequireApproval(ApprovalPrompt {
                    tool_use_id: call.tool_use_id.to_owned(),
                    tool_name: call.tool_name.to_owned(),
                    reason: format!("调用外部工具 `{}` 需要人工确认", call.tool_name),
                    remember_options: vec![RememberOption {
                        option_id: format!("tool:{}", call.tool_name),
                        label: format!("总是允许工具 `{}`", call.tool_name),
                        payload: RememberPayload::Tool {
                            tool_name: call.tool_name.to_owned(),
                        },
                    }],
                })
            }
        }
    }
}

impl Hook for ApprovalPolicyEngine {
    fn before_tool<'a>(
        &'a self,
        call: &'a BeforeToolCall<'_>,
    ) -> BoxFuture<'a, Result<ToolHookDecision, CoreError>> {
        Box::pin(std::future::ready(Ok(self.evaluate(call))))
    }
}

const fn shell_kind_to_syntax(kind: ShellKind) -> ShellSyntax {
    if kind.is_powershell() {
        ShellSyntax::PowerShell
    } else {
        ShellSyntax::Posix
    }
}

fn validate_command_step1(raw_cmd: &str, syntax: ShellSyntax) -> Result<(), String> {
    if raw_cmd.trim().is_empty() {
        return Err("命令参数不能为空".to_owned());
    }
    if raw_cmd.contains('\0') {
        return Err("命令参数包含非法空字符 (\\0)".to_owned());
    }
    let report = inspect_command_high_risk_baseline(raw_cmd, syntax);
    if !report.high_risk_matches.is_empty() {
        let details: Vec<String> = report
            .high_risk_matches
            .iter()
            .map(|hit| format!("{}（片段：`{}`）", hit.reason, hit.snippet))
            .collect();
        return Err(format!("命令命中内置高危拦截基线：{}", details.join("；")));
    }
    if !report.has_executable_command {
        return Err("命令解析后不包含有效可执行语句".to_owned());
    }
    Ok(())
}

#[cfg(test)]
#[path = "tests/engine.rs"]
mod tests;
