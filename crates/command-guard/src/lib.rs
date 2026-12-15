#![forbid(unsafe_code)]
#![cfg_attr(not(test), deny(clippy::let_underscore_must_use))]
//! `command-guard`：跨平台高危命令拦截基线、保守单命令安全前缀抽取/二次复检与内置只读白名单。
//!
//! 职责收敛为三项（零上层 crate 与运行时依赖）：
//! 1. 统一 7 类高危基线 + 空/分隔符语句检查入口（供 `approval-policy` 与 `tool-terminal` 共用）；
//! 2. 保守单命令安全前缀抽取与步 5 二次复检匹配；
//! 3. 保守内置只读命令白名单。

mod baseline;
mod lexer;
mod powershell_baseline;
mod unwrap;
mod whitelist;

pub use whitelist::{
    ShellSyntax, extract_safe_command_prefix, has_unquoted_redirection_or_wildcard_for,
    is_builtin_read_only_command, matches_remembered_command_prefix,
};

use baseline::{
    PipelineStageRoles, check_pipeline_baseline, check_single_command_baseline, detect_fork_bomb,
    detect_raw_device_redirection, is_remote_downloader, is_script_interpreter, is_stream_decoder,
};
use lexer::{
    push_unique_issue, split_pipeline_segments_for, split_statements_and_extract_subs_for,
    tokenize_simple_command_for,
};
use powershell_baseline::detect_scriptblock_remote_execution;
use unwrap::{
    extract_effective_command_for, extract_shell_inline_script, unwrap_outer_command_group_for,
};

const MAX_RECURSION_DEPTH: usize = 16;

/// 内置高危命令拦截基线分类（覆盖破坏性删除、裸设备写入、关机重启、Fork 炸弹、远程管道、提权/根目录权限、编码混淆）。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum HighRiskCategory {
    DestructiveDelete,
    DiskFormatOrRawWrite,
    SystemPowerControl,
    ForkBomb,
    RemotePipeExecution,
    PrivilegeEscalationOrRootPerm,
    EncodedScriptExecution,
}

/// 命中的单条高危命令基线记录。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HighRiskMatch {
    pub category: HighRiskCategory,
    pub snippet: String,
    pub reason: String,
}

/// 高危基线与可执行语句联合校验结果（供策略引擎与终端工具统一消费）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HighRiskBaselineReport {
    pub high_risk_matches: Vec<HighRiskMatch>,
    pub has_executable_command: bool,
}

impl HighRiskBaselineReport {
    /// 是否命中任意内置高危命令基线。
    #[must_use]
    pub fn has_high_risk(&self) -> bool {
        !self.high_risk_matches.is_empty()
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum LexParseIssue {
    UnclosedSingleQuote,
    UnclosedDoubleQuote,
    UnclosedBlockComment,
    UnclosedSubstitution,
    TrailingEscape,
    AnsiCQuoting,
    RecursionLimitExceeded,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct ParsedSimpleCommand {
    pub(crate) raw: String,
    pub(crate) tokens: Vec<String>,
    pub(crate) normalized_program: Option<String>,
}

#[derive(Debug, Default)]
pub(crate) struct InternalCommandReport {
    pub(crate) simple_commands: Vec<ParsedSimpleCommand>,
    pub(crate) high_risk_matches: Vec<HighRiskMatch>,
    pub(crate) parse_issues: Vec<LexParseIssue>,
}

impl InternalCommandReport {
    pub(crate) fn has_high_risk(&self) -> bool {
        !self.high_risk_matches.is_empty()
    }
}

/// 执行高危基线与有效可执行命令统一校验（按真实 `ShellSyntax` 驱动词法切分，覆盖 7 类基线与跨壳嵌套子脚本）。
#[must_use]
pub fn inspect_command_high_risk_baseline(
    raw_command: &str,
    syntax: ShellSyntax,
) -> HighRiskBaselineReport {
    let internal = analyze_internal(raw_command, syntax);
    HighRiskBaselineReport {
        high_risk_matches: internal.high_risk_matches,
        has_executable_command: !internal.simple_commands.is_empty(),
    }
}

pub(crate) fn analyze_internal(raw_command: &str, syntax: ShellSyntax) -> InternalCommandReport {
    let mut report = InternalCommandReport::default();
    analyze_recursive(raw_command, syntax, 0, &mut report);
    report
}

fn push_unique_high_risk(matches: &mut Vec<HighRiskMatch>, hit: HighRiskMatch) {
    if !matches
        .iter()
        .any(|m| m.category == hit.category && m.reason == hit.reason && m.snippet == hit.snippet)
    {
        matches.push(hit);
    }
}

fn analyze_recursive(
    raw: &str,
    syntax: ShellSyntax,
    depth: usize,
    out: &mut InternalCommandReport,
) {
    if depth > MAX_RECURSION_DEPTH {
        push_unique_issue(&mut out.parse_issues, LexParseIssue::RecursionLimitExceeded);
        return;
    }

    if let Some(hit) = detect_fork_bomb(raw) {
        push_unique_high_risk(&mut out.high_risk_matches, hit);
    }
    if let Some(hit) = detect_scriptblock_remote_execution(raw) {
        push_unique_high_risk(&mut out.high_risk_matches, hit);
    }

    let split = split_statements_and_extract_subs_for(raw, syntax);
    for issue in split.parse_issues {
        push_unique_issue(&mut out.parse_issues, issue);
    }

    let mut nested_scripts: Vec<(String, ShellSyntax)> =
        split.subcommands.into_iter().map(|s| (s, syntax)).collect();

    for stmt_raw in split.statements {
        let trimmed = stmt_raw.trim();
        if trimmed.is_empty() {
            continue;
        }

        let pipe_segments = split_pipeline_segments_for(trimmed, syntax);

        if pipe_segments.len() == 1
            && let Some((inner_group, trailing)) =
                unwrap_outer_command_group_for(pipe_segments[0].trim(), syntax)
        {
            if !trailing.is_empty()
                && let Some(dev_target) = detect_raw_device_redirection(trailing, syntax)
            {
                push_unique_high_risk(
                    &mut out.high_risk_matches,
                    HighRiskMatch {
                        category: HighRiskCategory::DiskFormatOrRawWrite,
                        snippet: trimmed.to_owned(),
                        reason: format!("禁止重定向直接写入裸设备 `{dev_target}`"),
                    },
                );
            }
            analyze_recursive(inner_group, syntax, depth + 1, out);
            continue;
        }

        let mut simple_cmds: Vec<ParsedSimpleCommand> = Vec::new();
        let mut stage_roles: Vec<PipelineStageRoles> = Vec::with_capacity(pipe_segments.len());

        for seg_raw in pipe_segments {
            let seg_trimmed = seg_raw.trim();
            if seg_trimmed.is_empty() {
                continue;
            }

            if let Some((inner_group, trailing)) =
                unwrap_outer_command_group_for(seg_trimmed, syntax)
            {
                if !trailing.is_empty()
                    && let Some(dev_target) = detect_raw_device_redirection(trailing, syntax)
                {
                    push_unique_high_risk(
                        &mut out.high_risk_matches,
                        HighRiskMatch {
                            category: HighRiskCategory::DiskFormatOrRawWrite,
                            snippet: seg_trimmed.to_owned(),
                            reason: format!("禁止重定向直接写入裸设备 `{dev_target}`"),
                        },
                    );
                }

                let mut group_report = InternalCommandReport::default();
                analyze_recursive(inner_group, syntax, depth + 1, &mut group_report);

                let roles = PipelineStageRoles {
                    is_downloader: group_report
                        .simple_commands
                        .iter()
                        .any(is_remote_downloader),
                    is_interpreter: group_report
                        .simple_commands
                        .iter()
                        .any(is_script_interpreter),
                    is_decoder: group_report.simple_commands.iter().any(is_stream_decoder),
                };
                stage_roles.push(roles);

                for issue in group_report.parse_issues {
                    push_unique_issue(&mut out.parse_issues, issue);
                }
                for hit in group_report.high_risk_matches {
                    push_unique_high_risk(&mut out.high_risk_matches, hit);
                }
                for inner_cmd in group_report.simple_commands {
                    simple_cmds.push(inner_cmd.clone());
                    out.simple_commands.push(inner_cmd);
                }
                continue;
            }

            let tokens = tokenize_simple_command_for(seg_trimmed, syntax);
            let normalized_program = {
                let effective = extract_effective_command_for(&tokens, syntax);
                nested_scripts.extend(effective.extra_scripts.into_iter().map(|s| (s, syntax)));

                if let Some(prog) = effective.program.as_deref()
                    && let Some((inline_script, sub_syntax)) =
                        extract_shell_inline_script(prog, effective.args, syntax)
                {
                    nested_scripts.push((inline_script, sub_syntax));
                }
                effective.program
            };

            let simple = ParsedSimpleCommand {
                raw: seg_trimmed.to_owned(),
                tokens,
                normalized_program,
            };
            stage_roles.push(PipelineStageRoles {
                is_downloader: is_remote_downloader(&simple),
                is_interpreter: is_script_interpreter(&simple),
                is_decoder: is_stream_decoder(&simple),
            });

            let mut cmd_matches = Vec::new();
            check_single_command_baseline(&simple, syntax, &mut cmd_matches);
            for hit in cmd_matches {
                push_unique_high_risk(&mut out.high_risk_matches, hit);
            }
            out.simple_commands.push(simple.clone());
            simple_cmds.push(simple);
        }

        let mut pipe_matches = Vec::new();
        check_pipeline_baseline(trimmed, &stage_roles, &simple_cmds, &mut pipe_matches);
        for hit in pipe_matches {
            push_unique_high_risk(&mut out.high_risk_matches, hit);
        }
    }

    for (sub, sub_syntax) in nested_scripts {
        let trimmed = sub.trim();
        if !trimmed.is_empty() {
            analyze_recursive(trimmed, sub_syntax, depth + 1, out);
        }
    }
}

#[cfg(test)]
mod tests;
