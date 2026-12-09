//! 策略规则匹配与最终裁决收敛纯函数。

use agent_core::{RiskLevel, ToolCallContext, ToolHookDecision};
use command_guard::{ShellSyntax, SimpleCommand, has_unquoted_redirection_or_wildcard_for};
use workspace_sandbox::{
    PathCheckOutcome, PathViolation, matches_inside_path_pattern, matches_outside_path_pattern,
    wildcard_match,
};

use crate::model::{PathArgCheck, PolicyEffect, PolicyRule, WorkspaceBoundary};

/// ADR-0022 第 4 节：PowerShell 语法下整条原始命令不满足保守判定时，`Allow` 命令规则一律视为未命中，
/// 防止 POSIX 拆分把 PowerShell 实际执行的多条语句看成一条而被 `git status*` 一类规则放行。
pub(crate) fn are_allow_command_rules_disabled(syntax: ShellSyntax, raw_command: &str) -> bool {
    syntax == ShellSyntax::PowerShell
        && has_unquoted_redirection_or_wildcard_for(raw_command, ShellSyntax::PowerShell)
}

/// 判断单条简单命令是否命中 `rule.matcher.command_pattern`（调用方需已确保模式存在）。
///
/// 安全限制规则（`Deny`/`Ask`）采用 ASCII 大小写不敏感，并同步匹配剥离路径前缀、引号、
/// 环境变量赋值与包装器后的归一化命令行，防止 `/usr/bin/git`、`"git"`、`env git` 绕过；
/// 放行规则（`Allow`）保持对原始命令文本的精确大小写匹配，避免无意扩大白名单。
pub(crate) fn command_pattern_matches(
    cmd_pat: &str,
    effect: PolicyEffect,
    cmd: &SimpleCommand,
    allow_command_rules_disabled: bool,
) -> bool {
    if matches!(effect, PolicyEffect::Allow) {
        !allow_command_rules_disabled && wildcard_match(cmd_pat, &cmd.raw, false)
    } else {
        wildcard_match(cmd_pat, &cmd.raw, true)
            || cmd
                .normalized_command_line()
                .is_some_and(|norm| wildcard_match(cmd_pat, &norm, true))
    }
}

pub(crate) fn rule_matches_non_command(
    rule: &PolicyRule,
    call: &ToolCallContext,
    path_checks: &[PathArgCheck],
    observed_boundary: Option<WorkspaceBoundary>,
) -> bool {
    if let Some(tool_pat) = &rule.matcher.tool_name
        && !wildcard_match(tool_pat, &call.tool_name, false)
    {
        return false;
    }

    match rule.matcher.workspace_boundary {
        WorkspaceBoundary::Any => {}
        WorkspaceBoundary::InsideWorkspace => {
            if observed_boundary != Some(WorkspaceBoundary::InsideWorkspace) {
                return false;
            }
        }
        WorkspaceBoundary::OutsideWorkspace => {
            if observed_boundary != Some(WorkspaceBoundary::OutsideWorkspace) {
                return false;
            }
        }
    }

    if let Some(path_pat) = &rule.matcher.path_pattern {
        if path_checks.is_empty() {
            return false;
        }
        let check_matches = |check: &PathArgCheck| match &check.outcome {
            PathCheckOutcome::InsideWorkspace {
                resolved_path,
                relative_path,
                ..
            } => matches_inside_path_pattern(
                path_pat,
                relative_path,
                &resolved_path.to_string_lossy(),
            ),
            PathCheckOutcome::Violation(v) => match v {
                PathViolation::OutsideWorkspace { resolved }
                | PathViolation::DeniedByPattern { resolved, .. } => {
                    matches_outside_path_pattern(path_pat, resolved)
                }
                _ => false,
            },
        };

        // 放行规则要求所有路径参数均满足路径模式（防多路径工具局部绕过）；
        // 限制规则（Deny/Ask）只要任意一条路径参数命中即生效。
        if matches!(rule.effect, PolicyEffect::Allow) {
            if !path_checks.iter().all(check_matches) {
                return false;
            }
        } else if !path_checks.iter().any(check_matches) {
            return false;
        }
    }

    true
}

pub(crate) fn push_unique_id(ids: &mut Vec<String>, id: &str) {
    if !ids.iter().any(|existing| existing == id) {
        ids.push(id.to_owned());
    }
}

pub(crate) fn resolve_final_decision(
    tool_name: &str,
    deny_reasons: &[String],
    ask_candidates: &[(RiskLevel, String)],
    all_allowed: bool,
    fallback_risk: RiskLevel,
) -> ToolHookDecision {
    if !deny_reasons.is_empty() {
        return ToolHookDecision::Deny {
            reason: join_unique_reasons(deny_reasons),
        };
    }

    if !ask_candidates.is_empty() {
        let max_risk = ask_candidates
            .iter()
            .map(|(risk, _)| *risk)
            .max()
            .unwrap_or(fallback_risk);
        let reasons: Vec<String> = ask_candidates
            .iter()
            .map(|(_, reason)| reason.clone())
            .collect();
        return ToolHookDecision::RequireApproval {
            reason: join_unique_reasons(&reasons),
            risk_level: max_risk,
        };
    }

    if all_allowed {
        return ToolHookDecision::Allow;
    }

    ToolHookDecision::RequireApproval {
        reason: format!("工具 `{tool_name}` 未命中任何放行规则，按默认策略需人工审批"),
        risk_level: fallback_risk,
    }
}

fn join_unique_reasons(reasons: &[String]) -> String {
    let mut unique: Vec<&str> = Vec::new();
    for r in reasons {
        let trimmed = r.trim();
        if !trimmed.is_empty() && !unique.contains(&trimmed) {
            unique.push(trimmed);
        }
    }
    unique.join("；")
}
