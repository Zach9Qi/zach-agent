//! 引号与转义感知的复合命令词法切分器（语句、管道、简单命令词元与重定向识别）。

mod pipeline;
mod statements;

pub(crate) use pipeline::{split_pipeline_segments, tokenize_simple_command};
pub(crate) use statements::split_statements_and_extract_subs;

use crate::CommandParseIssue;

pub(crate) struct StatementSplitResult {
    pub(crate) statements: Vec<String>,
    pub(crate) subcommands: Vec<String>,
    pub(crate) parse_issues: Vec<CommandParseIssue>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum RedirectionTokenKind {
    /// 自包含完整重定向（如 `2>&1`、`>&2`、`>/dev/null`、`&>/tmp/log`、`</dev/null`、`2>>err`）。
    SelfContained,
    /// 纯重定向操作符，需要消费后续 1 个目标词元（如 `>`、`>>`、`2>`、`&>`、`&>>`、`<`、`<>`）。
    NeedsTarget,
    /// 非重定向普通词元。
    NotRedirection,
}

pub(crate) fn push_unique_issue(issues: &mut Vec<CommandParseIssue>, issue: CommandParseIssue) {
    if !issues.contains(&issue) {
        issues.push(issue);
    }
}

/// 剥离前导 POSIX 逻辑取反符 `!`（如 `! (rm -rf /)`、`! { rm -rf /; }`）。
pub(crate) fn strip_leading_bangs(mut s: &str) -> &str {
    loop {
        let trimmed = s.trim_start();
        let Some(rest) = trimmed.strip_prefix('!') else {
            return trimmed;
        };
        if rest
            .chars()
            .next()
            .is_some_and(|c| c.is_whitespace() || c == '(' || c == '{')
        {
            s = rest;
        } else {
            return trimmed;
        }
    }
}

/// 判断命令组闭合符后的尾部是否仅由合法 shell 重定向构成（如 `2>&1`、`>/dev/null`、`</dev/null`、`2> err.log`）。
pub(crate) fn is_only_shell_redirections(trailing: &str) -> bool {
    let tokens = tokenize_simple_command(trailing);
    if tokens.is_empty() {
        return true;
    }
    let mut i = 0usize;
    while i < tokens.len() {
        match classify_redirection_token(&tokens[i]) {
            RedirectionTokenKind::SelfContained => i += 1,
            RedirectionTokenKind::NeedsTarget => {
                if i + 1 >= tokens.len() {
                    return false;
                }
                i += 2;
            }
            RedirectionTokenKind::NotRedirection => return false,
        }
    }
    true
}

pub(crate) fn classify_redirection_token(tok: &str) -> RedirectionTokenKind {
    // 跳过可选的前导数字文件描述符（如 `2>` 中的 `2`）
    let rest = tok.trim_start_matches(|c: char| c.is_ascii_digit());
    let op_len = if rest.starts_with("&>>") {
        3
    } else if rest.starts_with(">>")
        || rest.starts_with(">&")
        || rest.starts_with("<&")
        || rest.starts_with("&>")
        || rest.starts_with("<>")
        || rest.starts_with(">|")
    {
        2
    } else if rest.starts_with('>') || rest.starts_with('<') {
        1
    } else {
        return RedirectionTokenKind::NotRedirection;
    };

    let tail = &rest[op_len..];
    if tail.is_empty() {
        RedirectionTokenKind::NeedsTarget
    } else {
        RedirectionTokenKind::SelfContained
    }
}

pub(super) fn flush_non_empty(out: &mut Vec<String>, current: &mut String) {
    let trimmed = current.trim();
    if !trimmed.is_empty() {
        out.push(trimmed.to_owned());
    }
    current.clear();
}
