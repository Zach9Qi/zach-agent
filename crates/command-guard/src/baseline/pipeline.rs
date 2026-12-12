//! 管道级高危基线：远程下载直连解释器、编码解码直连解释器与进程替换/子表达式下载执行。

use crate::unwrap::normalize_posix_dash_flag;
use crate::{HighRiskCategory, HighRiskMatch, ParsedSimpleCommand};

#[derive(Debug, Clone, Copy)]
pub(crate) struct PipelineStageRoles {
    pub(crate) is_downloader: bool,
    pub(crate) is_interpreter: bool,
    pub(crate) is_decoder: bool,
}

pub(crate) fn is_remote_downloader(cmd: &ParsedSimpleCommand) -> bool {
    let lower_raw = cmd.raw.to_ascii_lowercase();
    if lower_raw.contains("downloadstring")
        || lower_raw.contains("downloadfile")
        || lower_raw.contains("downloaddata")
        || lower_raw.contains("net.webclient")
    {
        return true;
    }
    let Some(prog) = cmd.normalized_program.as_deref() else {
        return false;
    };
    match prog {
        "curl" | "wget" | "iwr" | "invoke-webrequest" | "irm" | "invoke-restmethod" | "fetch"
        | "lynx" | "bitsadmin" => true,
        "certutil" => cmd
            .tokens
            .iter()
            .any(|t| t.eq_ignore_ascii_case("-urlcache") || t.eq_ignore_ascii_case("/urlcache")),
        _ => false,
    }
}

pub(crate) fn is_script_interpreter(cmd: &ParsedSimpleCommand) -> bool {
    let Some(prog) = cmd.normalized_program.as_deref() else {
        return false;
    };
    matches!(
        prog,
        "sh" | "bash"
            | "zsh"
            | "dash"
            | "ash"
            | "ksh"
            | "fish"
            | "csh"
            | "tcsh"
            | "pwsh"
            | "powershell"
            | "cmd"
            | "iex"
            | "invoke-expression"
            | "eval"
            | "python"
            | "python3"
            | "perl"
            | "ruby"
            | "node"
            | "php"
            | "osascript"
    )
}

pub(crate) fn is_stream_decoder(cmd: &ParsedSimpleCommand) -> bool {
    let Some(prog) = cmd.normalized_program.as_deref() else {
        return false;
    };
    match prog {
        "base64" => cmd.tokens.iter().any(|t| {
            normalize_posix_dash_flag(t).is_some_and(|flag| {
                flag == "-d"
                    || flag == "-D"
                    || flag == "--decode"
                    || (!flag.starts_with("--") && flag[1..].contains('d'))
            })
        }),
        "xxd" => cmd
            .tokens
            .iter()
            .any(|t| normalize_posix_dash_flag(t).as_deref() == Some("-r")),
        "openssl" => cmd
            .tokens
            .iter()
            .any(|t| normalize_posix_dash_flag(t).as_deref() == Some("-d")),
        _ => false,
    }
}

pub(crate) fn check_pipeline_baseline(
    stmt_raw: &str,
    stage_roles: &[PipelineStageRoles],
    cmds: &[ParsedSimpleCommand],
    matches: &mut Vec<HighRiskMatch>,
) {
    // 1. 跨管道远程脚本执行：下载器（含命令组） | ... | 解释器（含命令组）
    if stage_roles.len() >= 2 {
        let first_downloader = stage_roles.iter().position(|r| r.is_downloader);
        if let Some(dl_idx) = first_downloader
            && stage_roles[dl_idx + 1..].iter().any(|r| r.is_interpreter)
        {
            matches.push(HighRiskMatch {
                category: HighRiskCategory::RemotePipeExecution,
                snippet: stmt_raw.to_owned(),
                reason: "禁止将远程下载内容通过管道直连解释器执行".to_owned(),
            });
        }

        // 2. 跨管道编码解码直连解释器：base64 -d | sh
        let first_decoder = stage_roles.iter().position(|r| r.is_decoder);
        if let Some(dec_idx) = first_decoder
            && stage_roles[dec_idx + 1..].iter().any(|r| r.is_interpreter)
        {
            matches.push(HighRiskMatch {
                category: HighRiskCategory::EncodedScriptExecution,
                snippet: stmt_raw.to_owned(),
                reason: "禁止将编码解码输出直接通过管道送入解释器执行".to_owned(),
            });
        }
    }

    // 3. 单段内进程替换/括号直连远程下载执行，例如 `bash <(curl ...)`、`iex (irm ...)`
    for cmd in cmds {
        let Some(prog) = cmd.normalized_program.as_deref() else {
            continue;
        };
        let is_exec = is_script_interpreter(cmd) || prog == "source" || prog == ".";
        if !is_exec {
            continue;
        }
        let lower_raw = cmd.raw.to_ascii_lowercase();
        let has_inline_sub = lower_raw.contains("<(")
            || lower_raw.contains("$(")
            || lower_raw.contains('`')
            || ((prog == "iex" || prog == "invoke-expression") && lower_raw.contains('('));
        if has_inline_sub && contains_downloader_word(&lower_raw) {
            matches.push(HighRiskMatch {
                category: HighRiskCategory::RemotePipeExecution,
                snippet: cmd.raw.clone(),
                reason: "禁止通过进程替换或子表达式直接执行远程脚本".to_owned(),
            });
        }
    }
}

pub(crate) fn contains_downloader_word(lower_text: &str) -> bool {
    if lower_text.contains("downloadstring")
        || lower_text.contains("downloadfile")
        || lower_text.contains("net.webclient")
    {
        return true;
    }
    const DOWNLOADERS: [&str; 8] = [
        "curl",
        "wget",
        "iwr",
        "invoke-webrequest",
        "irm",
        "invoke-restmethod",
        "fetch",
        "bitsadmin",
    ];
    let mut token = String::new();
    for ch in lower_text.chars() {
        if ch.is_ascii_alphanumeric() || ch == '-' || ch == '_' {
            token.push(ch);
        } else if ch == '\\' || ch == '`' {
            // 忽略单字符反斜杠与 PowerShell 反引号混淆（如 `c\url`、`i`r`m`）
            continue;
        } else {
            if DOWNLOADERS.contains(&token.as_str()) {
                return true;
            }
            token.clear();
        }
    }
    DOWNLOADERS.contains(&token.as_str())
}
