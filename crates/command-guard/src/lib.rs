#![forbid(unsafe_code)]
//! `command-guard`：跨平台命令词法切分、包装器解包、高危基线分析与安全前缀白名单。
//!
//! 严格按 [ADR-0009](../../docs/architecture/adr/0009-approval-policy-and-workspace-boundary.md)、
//! [ADR-0012](../../docs/architecture/adr/0012-builtin-tools-session-workspace-and-in-stream-approval.md) 与
//! [ADR-0020](../../docs/architecture/adr/0020-architecture-boundaries-and-primitives-extraction.md) 冻结的安全契约：
//! - 零 `agent-core`、`approval-policy`、数据库、HTTP 与桌面壳依赖，可被策略层、终端工具与宿主统一复用；
//! - 三步两级命令分析：原始命令级基线（Fork 炸弹）→ 引号/转义感知语句拆解与管道级基线 → 简单命令拆解与单命令基线；
//! - 统一跨平台重定向/通配符词法复检与受控安全前缀白名单分类，消除宿主与策略层两套词法器漂移。

mod baseline;
mod lexer;
mod powershell_baseline;
mod unwrap;
mod whitelist;

pub use whitelist::{
    SafeCommandPrefix, ShellSyntax, classify_safe_command_prefix_for,
    has_unquoted_redirection_or_wildcard_for,
};

use baseline::{
    PipelineStageRoles, check_pipeline_baseline, check_single_command_baseline, detect_fork_bomb,
    detect_raw_device_redirection, is_remote_downloader, is_script_interpreter, is_stream_decoder,
};
use lexer::{
    push_unique_issue, split_pipeline_segments, split_statements_and_extract_subs,
    tokenize_simple_command,
};
use powershell_baseline::{detect_scriptblock_remote_execution, strip_powershell_backticks};
use unwrap::{extract_effective_command, extract_shell_inline_script, unwrap_outer_command_group};

const MAX_RECURSION_DEPTH: usize = 16;

/// 内置高危命令拦截基线分类（见 ADR-0009 第 4 节）。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum HighRiskCategory {
    /// 破坏性递归/强制删除系统根、盘符根、家目录或父目录。
    DestructiveDelete,
    /// 磁盘格式化、分区或裸设备写入。
    DiskFormatOrRawWrite,
    /// 系统关机或重启。
    SystemPowerControl,
    /// Fork 炸弹与自毁指令。
    ForkBomb,
    /// 远程脚本经管道或进程替换直连解释器执行。
    RemotePipeExecution,
    /// 提权或系统根目录破坏性权限/属主变更。
    PrivilegeEscalationOrRootPerm,
    /// 编码混淆脚本执行。
    EncodedScriptExecution,
}

/// 命中的单条高危命令基线记录。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HighRiskMatch {
    pub category: HighRiskCategory,
    pub snippet: String,
    pub reason: String,
}

/// 命令拆解过程中的不可安全解析告警（禁止落入 `Allow`）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CommandParseIssue {
    UnclosedSingleQuote,
    UnclosedDoubleQuote,
    UnclosedSubstitution,
    TrailingEscape,
    AnsiCQuoting,
    RecursionLimitExceeded,
}

impl CommandParseIssue {
    /// 生成中文告警说明。
    #[must_use]
    pub const fn reason(&self) -> &'static str {
        match self {
            Self::UnclosedSingleQuote => "命令包含未闭合单引号，禁止自动放行",
            Self::UnclosedDoubleQuote => "命令包含未闭合双引号，禁止自动放行",
            Self::UnclosedSubstitution => {
                "命令包含未闭合命令替换、命令组或进程替换结构，禁止自动放行"
            }
            Self::TrailingEscape => "命令末尾包含悬空转义反斜杠，禁止自动放行",
            Self::AnsiCQuoting => "命令包含 ANSI-C 转义引号 ($'...') 混淆风险，禁止自动放行",
            Self::RecursionLimitExceeded => "命令嵌套替换超过安全深度上限，禁止自动放行",
        }
    }
}

/// 拆解后的单个简单命令（已剥离管道符，保留词法归一化信息）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SimpleCommand {
    /// 原始简单命令文本（去除首尾空白）。
    pub raw: String,
    /// 剥离引号后的词元列表。
    pub tokens: Vec<String>,
    /// 归一化后的实际可执行程序名（剥离前导环境变量赋值、包装器、路径前缀、反斜杠混淆、`.exe` 后缀并转 ASCII 小写）。
    pub normalized_program: Option<String>,
}

impl SimpleCommand {
    /// 构造剥离前导环境变量、包装器、引号、路径前缀与反斜杠混淆后的归一化命令行，
    /// 供 `Deny` / `Ask` 命令模式规则防止 `/usr/bin/git`、`"git"`、`env git` 等变形绕过。
    #[must_use]
    pub fn normalized_command_line(&self) -> Option<String> {
        let effective = extract_effective_command(&self.tokens);
        let prog = effective.program?;
        if effective.args.is_empty() {
            Some(prog)
        } else {
            Some(format!("{prog} {}", effective.args.join(" ")))
        }
    }
}

/// 按语句分隔符切分后的单条管道语句。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CommandStatement {
    pub raw: String,
    pub commands: Vec<SimpleCommand>,
}

/// 整条命令的两级拆解与高危基线分析结果。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CommandAnalysis {
    pub raw_command: String,
    pub statements: Vec<CommandStatement>,
    pub simple_commands: Vec<SimpleCommand>,
    pub high_risk_matches: Vec<HighRiskMatch>,
    pub parse_issues: Vec<CommandParseIssue>,
}

impl CommandAnalysis {
    /// 是否命中任意内置高危命令基线。
    #[must_use]
    pub fn has_high_risk(&self) -> bool {
        !self.high_risk_matches.is_empty()
    }

    /// 是否存在不可安全解析的引号或命令替换结构。
    #[must_use]
    pub fn has_parse_issues(&self) -> bool {
        !self.parse_issues.is_empty()
    }
}

/// 复合命令拆解与内置高危基线检测器（同步纯函数，可供策略层与终端工具执行期纵深防御共同复用）。
#[derive(Debug, Clone, Copy, Default)]
pub struct CommandAnalyzer {
    enable_high_risk_baseline: bool,
}

impl CommandAnalyzer {
    /// 创建命令分析器，按 `enable_high_risk_baseline` 决定是否启用 ADR-0009 高危命令基线。
    #[must_use]
    pub const fn new(enable_high_risk_baseline: bool) -> Self {
        Self {
            enable_high_risk_baseline,
        }
    }

    /// 返回是否启用了高危基线。
    #[must_use]
    pub const fn high_risk_baseline_enabled(&self) -> bool {
        self.enable_high_risk_baseline
    }

    /// 执行三步两级命令拆解与高危基线检查。
    #[must_use]
    pub fn analyze(&self, raw_command: &str) -> CommandAnalysis {
        let mut analysis = CommandAnalysis {
            raw_command: raw_command.to_owned(),
            statements: Vec::new(),
            simple_commands: Vec::new(),
            high_risk_matches: Vec::new(),
            parse_issues: Vec::new(),
        };
        self.analyze_recursive(raw_command, 0, true, &mut analysis);
        self.merge_debackticked_baseline(raw_command, 0, &mut analysis);
        analysis
    }

    /// PowerShell 允许用成对/奇数反引号拆分程序名与参数（如 ``c`u`r`l ... | s`h``、``R`emove-I`tem -R`ecurse C:\``）；
    /// 在保持主 POSIX 词法拆解结果不变的前提下，对单引号外去反引号的副本执行高危基线旁路扫描并合入命中项。
    fn merge_debackticked_baseline(&self, raw: &str, depth: usize, out: &mut CommandAnalysis) {
        if !self.enable_high_risk_baseline || depth > MAX_RECURSION_DEPTH || !raw.contains('`') {
            return;
        }
        let debackticked = strip_powershell_backticks(raw);
        if debackticked == raw {
            return;
        }
        let mut ps_analysis = CommandAnalysis {
            raw_command: debackticked.clone(),
            statements: Vec::new(),
            simple_commands: Vec::new(),
            high_risk_matches: Vec::new(),
            parse_issues: Vec::new(),
        };
        self.analyze_recursive(&debackticked, depth + 1, false, &mut ps_analysis);
        let orig_snippet = raw.trim();
        for mut hit in ps_analysis.high_risk_matches {
            hit.snippet = orig_snippet.to_owned();
            if !out
                .high_risk_matches
                .iter()
                .any(|m| m.category == hit.category && m.reason == hit.reason)
            {
                out.high_risk_matches.push(hit);
            }
        }
    }

    fn analyze_recursive(
        &self,
        raw: &str,
        depth: usize,
        record_top_statements: bool,
        out: &mut CommandAnalysis,
    ) {
        if depth > MAX_RECURSION_DEPTH {
            push_unique_issue(
                &mut out.parse_issues,
                CommandParseIssue::RecursionLimitExceeded,
            );
            return;
        }

        // 第 1 步：原始命令级基线（拆解前捕获 Fork 炸弹、`[scriptblock]::Create` 远程执行等跨分隔符特征）
        if self.enable_high_risk_baseline
            && let Some(hit) = detect_fork_bomb(raw)
        {
            out.high_risk_matches.push(hit);
        }
        if self.enable_high_risk_baseline
            && let Some(hit) = detect_scriptblock_remote_execution(raw)
        {
            out.high_risk_matches.push(hit);
        }

        // 第 2 步：引号/转义感知拆分语句并提取嵌套命令替换与进程替换
        let split = split_statements_and_extract_subs(raw);
        for issue in split.parse_issues {
            push_unique_issue(&mut out.parse_issues, issue);
        }

        let mut nested_scripts = split.subcommands;

        for stmt_raw in split.statements {
            let trimmed = stmt_raw.trim();
            if trimmed.is_empty() {
                continue;
            }

            let pipe_segments = split_pipeline_segments(trimmed);

            // 若整条语句被外层子壳 `(...)` 或花括号组 `{ ...; }` 包裹（允许附带前导 `!` 与尾部重定向），
            // 先对尾部重定向运行裸设备写入检查，再剥离外层定界符递归展开，
            // 避免把带 `(` / `{` 或尾部 `2>&1`/`>/dev/null` 的命令组误当作普通简单命令从而漏检基线。
            if pipe_segments.len() == 1
                && let Some((inner_group, trailing)) =
                    unwrap_outer_command_group(pipe_segments[0].trim())
            {
                if self.enable_high_risk_baseline
                    && !trailing.is_empty()
                    && let Some(dev_target) = detect_raw_device_redirection(trailing)
                {
                    out.high_risk_matches.push(HighRiskMatch {
                        category: HighRiskCategory::DiskFormatOrRawWrite,
                        snippet: trimmed.to_owned(),
                        reason: format!("禁止重定向直接写入裸设备 `{dev_target}`"),
                    });
                }
                self.analyze_recursive(inner_group, depth + 1, record_top_statements, out);
                continue;
            }

            let mut simple_cmds: Vec<SimpleCommand> = Vec::new();
            let mut stage_roles: Vec<PipelineStageRoles> = Vec::with_capacity(pipe_segments.len());

            for seg_raw in pipe_segments {
                let seg_trimmed = seg_raw.trim();
                if seg_trimmed.is_empty() {
                    continue;
                }

                // 管道中的某一段是子壳/命令组（含带重定向后缀或前导 `!`，如 `(curl x) 2>&1 | sh`）
                if let Some((inner_group, trailing)) = unwrap_outer_command_group(seg_trimmed) {
                    if self.enable_high_risk_baseline
                        && !trailing.is_empty()
                        && let Some(dev_target) = detect_raw_device_redirection(trailing)
                    {
                        out.high_risk_matches.push(HighRiskMatch {
                            category: HighRiskCategory::DiskFormatOrRawWrite,
                            snippet: seg_trimmed.to_owned(),
                            reason: format!("禁止重定向直接写入裸设备 `{dev_target}`"),
                        });
                    }

                    let mut group_analysis = CommandAnalysis {
                        raw_command: inner_group.to_owned(),
                        statements: Vec::new(),
                        simple_commands: Vec::new(),
                        high_risk_matches: Vec::new(),
                        parse_issues: Vec::new(),
                    };
                    self.analyze_recursive(inner_group, depth + 1, false, &mut group_analysis);

                    let roles = PipelineStageRoles {
                        is_downloader: group_analysis
                            .simple_commands
                            .iter()
                            .any(is_remote_downloader),
                        is_interpreter: group_analysis
                            .simple_commands
                            .iter()
                            .any(is_script_interpreter),
                        is_decoder: group_analysis.simple_commands.iter().any(is_stream_decoder),
                    };
                    stage_roles.push(roles);

                    for issue in group_analysis.parse_issues {
                        push_unique_issue(&mut out.parse_issues, issue);
                    }
                    out.high_risk_matches
                        .extend(group_analysis.high_risk_matches);
                    for inner_cmd in group_analysis.simple_commands {
                        simple_cmds.push(inner_cmd.clone());
                        out.simple_commands.push(inner_cmd);
                    }
                    continue;
                }

                let tokens = tokenize_simple_command(seg_trimmed);
                let normalized_program = {
                    let effective = extract_effective_command(&tokens);
                    nested_scripts.extend(effective.extra_scripts);

                    // 提取包装器内联脚本文本（如 bash -c "..." / bash -c -- "..." / cmd /c / pwsh -Command:...）
                    if let Some(prog) = effective.program.as_deref()
                        && let Some(inline_script) =
                            extract_shell_inline_script(prog, effective.args)
                    {
                        nested_scripts.push(inline_script);
                    }
                    effective.program
                };

                let simple = SimpleCommand {
                    raw: seg_trimmed.to_owned(),
                    tokens,
                    normalized_program,
                };
                stage_roles.push(PipelineStageRoles {
                    is_downloader: is_remote_downloader(&simple),
                    is_interpreter: is_script_interpreter(&simple),
                    is_decoder: is_stream_decoder(&simple),
                });

                if self.enable_high_risk_baseline {
                    check_single_command_baseline(&simple, &mut out.high_risk_matches);
                }
                out.simple_commands.push(simple.clone());
                simple_cmds.push(simple);
            }

            // 第 2 步后半：对整条管道语句运行管道级高危基线（支持跨命令组管道）
            if self.enable_high_risk_baseline {
                check_pipeline_baseline(
                    trimmed,
                    &stage_roles,
                    &simple_cmds,
                    &mut out.high_risk_matches,
                );
            }

            if record_top_statements && !simple_cmds.is_empty() {
                out.statements.push(CommandStatement {
                    raw: trimmed.to_owned(),
                    commands: simple_cmds,
                });
            }
        }

        // 递归分析提取出的 `...`、$(...)、<(...)、bash -c、pwsh -c、env -S 等嵌套子命令，
        // 并对每段子脚本补做单引号外 PowerShell 去反引号高危基线旁路扫描（封堵 `pwsh -c 'R`emove-I`tem ...'` 绕过）。
        for sub in nested_scripts {
            let trimmed = sub.trim();
            if !trimmed.is_empty() {
                self.analyze_recursive(trimmed, depth + 1, false, out);
                self.merge_debackticked_baseline(trimmed, depth + 1, out);
            }
        }
    }
}

#[cfg(test)]
mod tests;
