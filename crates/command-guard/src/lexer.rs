//! 引号与转义感知的复合命令词法切分器（语句、管道、简单命令词元与重定向识别）。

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

fn at_command_group_position(current: &str) -> bool {
    let trimmed = current.trim_end();
    if trimmed.is_empty() || trimmed.ends_with('|') || trimmed.ends_with("|&") {
        return true;
    }
    // 支持前导 POSIX 取反符 `!`（例如 `! (rm -rf /)`、`cmd | ! { rm -rf /; }`）
    let after_pipe = trimmed
        .rsplit_once('|')
        .map_or(trimmed, |(_, right)| right.trim_start_matches('&'))
        .trim();
    !after_pipe.is_empty() && after_pipe.split_whitespace().all(|tok| tok == "!")
}

// 存量词法拆分状态机（> 150 行），待后续拆小函数；不要对新函数加 allow。
#[allow(clippy::too_many_lines)]
pub(crate) fn split_statements_and_extract_subs(raw: &str) -> StatementSplitResult {
    let chars: Vec<char> = raw.chars().collect();
    let len = chars.len();
    let mut i = 0usize;

    let mut in_single = false;
    let mut in_double = false;
    let mut current = String::new();
    let mut statements = Vec::new();
    let mut subcommands = Vec::new();
    let mut parse_issues = Vec::new();

    while i < len {
        let ch = chars[i];

        if in_single {
            current.push(ch);
            if ch == '\'' {
                in_single = false;
            }
            i += 1;
            continue;
        }

        if in_double {
            if ch == '\\' {
                if i + 1 < len {
                    current.push(ch);
                    current.push(chars[i + 1]);
                    i += 2;
                } else {
                    current.push(ch);
                    push_unique_issue(&mut parse_issues, CommandParseIssue::TrailingEscape);
                    i += 1;
                }
                continue;
            }
            if ch == '"' {
                in_double = false;
                current.push(ch);
                i += 1;
                continue;
            }
            if ch == '$' && i + 1 < len && chars[i + 1] == '(' {
                let (next_i, extracted) = consume_paren_group(&chars, i + 2, &mut parse_issues);
                for c in &chars[i..next_i] {
                    current.push(*c);
                }
                if let Some(sub) = extracted {
                    subcommands.push(sub);
                }
                i = next_i;
                continue;
            }
            if ch == '`' {
                let (next_i, extracted) = consume_backtick_group(&chars, i + 1, &mut parse_issues);
                for c in &chars[i..next_i] {
                    current.push(*c);
                }
                if let Some(sub) = extracted {
                    subcommands.push(sub);
                }
                i = next_i;
                continue;
            }
            current.push(ch);
            i += 1;
            continue;
        }

        // --- 引号外 ---
        if ch == '$' && i + 1 < len && chars[i + 1] == '\'' {
            // ANSI-C quoting ($'...') 可用 \xHH / \uHHHH 混淆任意命令名
            push_unique_issue(&mut parse_issues, CommandParseIssue::AnsiCQuoting);
            let next_i = consume_ansi_c_quote(&chars, i, &mut current, &mut parse_issues);
            i = next_i;
            continue;
        }

        if ch == '\'' {
            in_single = true;
            current.push(ch);
            i += 1;
            continue;
        }

        if ch == '"' {
            in_double = true;
            current.push(ch);
            i += 1;
            continue;
        }

        if ch == '\\' {
            if i + 1 < len {
                current.push(ch);
                current.push(chars[i + 1]);
                i += 2;
            } else {
                current.push(ch);
                push_unique_issue(&mut parse_issues, CommandParseIssue::TrailingEscape);
                i += 1;
            }
            continue;
        }

        // 命令替换 $(...) 或算术展开 $((...))
        if ch == '$' && i + 1 < len && chars[i + 1] == '(' {
            let (next_i, extracted) = consume_paren_group(&chars, i + 2, &mut parse_issues);
            for c in &chars[i..next_i] {
                current.push(*c);
            }
            if let Some(sub) = extracted {
                subcommands.push(sub);
            }
            i = next_i;
            continue;
        }

        // 进程替换 <(...) / >(...)
        if (ch == '<' || ch == '>') && i + 1 < len && chars[i + 1] == '(' {
            let (next_i, extracted) = consume_paren_group(&chars, i + 2, &mut parse_issues);
            for c in &chars[i..next_i] {
                current.push(*c);
            }
            if let Some(sub) = extracted {
                subcommands.push(sub);
            }
            i = next_i;
            continue;
        }

        // 独立子壳命令组 `(...)`（位于语句或管道段开头，整块消费以保留内部管道/分隔符供递归展开）
        if ch == '(' && at_command_group_position(&current) {
            let (next_i, _) = consume_paren_group(&chars, i + 1, &mut parse_issues);
            for c in &chars[i..next_i] {
                current.push(*c);
            }
            i = next_i;
            continue;
        }

        // 花括号命令组 `{ ...; }`（位于语句或管道段开头，避免误消费 `echo {1,2}` 类参数花括号扩展）
        if ch == '{' && at_command_group_position(&current) {
            let (next_i, _) = consume_brace_group(&chars, i + 1, &mut parse_issues);
            for c in &chars[i..next_i] {
                current.push(*c);
            }
            i = next_i;
            continue;
        }

        // 反引号命令替换 `...`
        if ch == '`' {
            let (next_i, extracted) = consume_backtick_group(&chars, i + 1, &mut parse_issues);
            for c in &chars[i..next_i] {
                current.push(*c);
            }
            if let Some(sub) = extracted {
                subcommands.push(sub);
            }
            i = next_i;
            continue;
        }

        // 语句分隔符：换行或分号
        if ch == '\n' || ch == '\r' || ch == ';' {
            flush_non_empty(&mut statements, &mut current);
            i += 1;
            continue;
        }

        // 管道 / 逻辑或：区分 `||`（语句分隔）、`|&`（管道合并 stderr）与 `|`（管道）
        if ch == '|' {
            if i + 1 < len && chars[i + 1] == '|' {
                flush_non_empty(&mut statements, &mut current);
                i += 2;
            } else if i + 1 < len && chars[i + 1] == '&' {
                current.push('|');
                current.push('&');
                i += 2;
            } else {
                current.push('|');
                i += 1;
            }
            continue;
        }

        // 合法文件描述符重定向 `>&` / `<&`（如 `2>&1`、`1>&2`、`>&2`、`0<&3`、`>&-`）：绝不拆 `&`
        if (ch == '>' || ch == '<') && i + 1 < len && chars[i + 1] == '&' {
            current.push(ch);
            current.push('&');
            i += 2;
            continue;
        }

        // `&` 家族：`&&`（语句分隔）、`&>>`/`&>`（合法重定向，不切分）、其余独立 `&`（语句分隔！）
        if ch == '&' {
            if i + 1 < len && chars[i + 1] == '&' {
                flush_non_empty(&mut statements, &mut current);
                i += 2;
            } else if i + 1 < len && chars[i + 1] == '>' {
                current.push('&');
                current.push('>');
                i += 2;
                if i < len && chars[i] == '>' {
                    current.push('>');
                    i += 1;
                }
            } else {
                // 未加引号的独立 `&`（POSIX 后台执行或 cmd 命令连接符）：必须切分语句！
                flush_non_empty(&mut statements, &mut current);
                i += 1;
            }
            continue;
        }

        current.push(ch);
        i += 1;
    }

    if in_single {
        push_unique_issue(&mut parse_issues, CommandParseIssue::UnclosedSingleQuote);
    }
    if in_double {
        push_unique_issue(&mut parse_issues, CommandParseIssue::UnclosedDoubleQuote);
    }
    flush_non_empty(&mut statements, &mut current);

    StatementSplitResult {
        statements,
        subcommands,
        parse_issues,
    }
}

/// 消费自 `start`（指向 `$` 且 `chars[start + 1] == '\''`）开始的 ANSI-C 引号字面量，
/// 正确跳过内部的 `\'` 与 `\\` 转义，避免破坏后续引号边界。
fn consume_ansi_c_quote(
    chars: &[char],
    start: usize,
    out: &mut String,
    parse_issues: &mut Vec<CommandParseIssue>,
) -> usize {
    let len = chars.len();
    out.push('$');
    out.push('\'');
    let mut i = start + 2;
    let mut closed = false;
    while i < len {
        let c = chars[i];
        out.push(c);
        if c == '\\' && i + 1 < len {
            out.push(chars[i + 1]);
            i += 2;
            continue;
        }
        i += 1;
        if c == '\'' {
            closed = true;
            break;
        }
    }
    if !closed {
        push_unique_issue(parse_issues, CommandParseIssue::UnclosedSingleQuote);
    }
    i
}

fn flush_non_empty(out: &mut Vec<String>, current: &mut String) {
    let trimmed = current.trim();
    if !trimmed.is_empty() {
        out.push(trimmed.to_owned());
    }
    current.clear();
}

/// 消费自 `start`（紧跟 `$(` / `<(` / `>(` / `(` 之后）起至配对 `)` 为止的分组内容。
fn consume_paren_group(
    chars: &[char],
    start: usize,
    parse_issues: &mut Vec<CommandParseIssue>,
) -> (usize, Option<String>) {
    consume_delimited_group(chars, start, '(', ')', parse_issues)
}

/// 消费自 `start`（紧跟 `{` 之后）起至配对 `}` 为止的命令组内容。
fn consume_brace_group(
    chars: &[char],
    start: usize,
    parse_issues: &mut Vec<CommandParseIssue>,
) -> (usize, Option<String>) {
    consume_delimited_group(chars, start, '{', '}', parse_issues)
}

fn consume_delimited_group(
    chars: &[char],
    start: usize,
    open: char,
    close: char,
    parse_issues: &mut Vec<CommandParseIssue>,
) -> (usize, Option<String>) {
    let len = chars.len();
    let mut i = start;
    let mut depth = 1usize;
    let mut in_single = false;
    let mut in_double = false;
    let mut content = String::new();

    while i < len {
        let ch = chars[i];
        if in_single {
            if ch == '\'' {
                in_single = false;
            }
            content.push(ch);
            i += 1;
            continue;
        }
        if in_double {
            if ch == '\\' && i + 1 < len {
                content.push(ch);
                content.push(chars[i + 1]);
                i += 2;
                continue;
            }
            if ch == '"' {
                in_double = false;
            }
            content.push(ch);
            i += 1;
            continue;
        }
        if ch == '$' && i + 1 < len && chars[i + 1] == '\'' {
            push_unique_issue(parse_issues, CommandParseIssue::AnsiCQuoting);
            i = consume_ansi_c_quote(chars, i, &mut content, parse_issues);
            continue;
        }
        if ch == '\\' && i + 1 < len {
            content.push(ch);
            content.push(chars[i + 1]);
            i += 2;
            continue;
        }
        if ch == '\'' {
            in_single = true;
            content.push(ch);
            i += 1;
            continue;
        }
        if ch == '"' {
            in_double = true;
            content.push(ch);
            i += 1;
            continue;
        }
        if ch == open {
            depth += 1;
            content.push(ch);
            i += 1;
            continue;
        }
        if ch == close {
            depth -= 1;
            i += 1;
            if depth == 0 {
                return (i, Some(content));
            }
            content.push(ch);
            continue;
        }
        content.push(ch);
        i += 1;
    }

    push_unique_issue(parse_issues, CommandParseIssue::UnclosedSubstitution);
    (len, Some(content))
}

/// 消费自 `start`（紧跟开反引号 `` ` `` 之后）起至配对闭反引号为止的内容。
fn consume_backtick_group(
    chars: &[char],
    start: usize,
    parse_issues: &mut Vec<CommandParseIssue>,
) -> (usize, Option<String>) {
    let len = chars.len();
    let mut i = start;
    let mut content = String::new();

    while i < len {
        let ch = chars[i];
        if ch == '\\' && i + 1 < len {
            let next = chars[i + 1];
            if next == '`' || next == '\\' || next == '$' {
                content.push(next);
            } else {
                content.push(ch);
                content.push(next);
            }
            i += 2;
            continue;
        }
        if ch == '`' {
            return (i + 1, Some(content));
        }
        content.push(ch);
        i += 1;
    }

    push_unique_issue(parse_issues, CommandParseIssue::UnclosedSubstitution);
    (len, Some(content))
}

/// 沿未加引号的 `|` 与 `|&` 将单条管道语句拆分为多个简单命令段（跳过嵌套 `(...)`/`{...}`/`...` 与 `$'...'` 内部）。
pub(crate) fn split_pipeline_segments(stmt: &str) -> Vec<String> {
    let chars: Vec<char> = stmt.chars().collect();
    let len = chars.len();
    let mut i = 0usize;
    let mut in_single = false;
    let mut in_double = false;
    let mut in_backtick = false;
    let mut paren_depth = 0usize;
    let mut brace_depth = 0usize;
    let mut current = String::new();
    let mut segments = Vec::new();

    while i < len {
        let ch = chars[i];
        if in_single {
            current.push(ch);
            if ch == '\'' {
                in_single = false;
            }
            i += 1;
            continue;
        }
        if in_double {
            if ch == '\\' && i + 1 < len {
                current.push(ch);
                current.push(chars[i + 1]);
                i += 2;
                continue;
            }
            current.push(ch);
            if ch == '"' {
                in_double = false;
            }
            i += 1;
            continue;
        }
        if in_backtick {
            if ch == '\\' && i + 1 < len {
                current.push(ch);
                current.push(chars[i + 1]);
                i += 2;
                continue;
            }
            current.push(ch);
            if ch == '`' {
                in_backtick = false;
            }
            i += 1;
            continue;
        }

        // 引号外 ANSI-C 引号 `$'...'`：正确消费内部的 `\'` 转义，防止后续管道符被吞入单引号！
        if ch == '$' && i + 1 < len && chars[i + 1] == '\'' {
            current.push('$');
            current.push('\'');
            i += 2;
            while i < len {
                let c = chars[i];
                current.push(c);
                if c == '\\' && i + 1 < len {
                    current.push(chars[i + 1]);
                    i += 2;
                    continue;
                }
                i += 1;
                if c == '\'' {
                    break;
                }
            }
            continue;
        }

        if ch == '\\' && i + 1 < len {
            current.push(ch);
            current.push(chars[i + 1]);
            i += 2;
            continue;
        }

        match ch {
            '\'' => {
                in_single = true;
                current.push(ch);
                i += 1;
            }
            '"' => {
                in_double = true;
                current.push(ch);
                i += 1;
            }
            '`' => {
                in_backtick = true;
                current.push(ch);
                i += 1;
            }
            '(' => {
                paren_depth += 1;
                current.push(ch);
                i += 1;
            }
            ')' => {
                paren_depth = paren_depth.saturating_sub(1);
                current.push(ch);
                i += 1;
            }
            '{' => {
                brace_depth += 1;
                current.push(ch);
                i += 1;
            }
            '}' => {
                brace_depth = brace_depth.saturating_sub(1);
                current.push(ch);
                i += 1;
            }
            '|' if paren_depth == 0 && brace_depth == 0 => {
                if i + 1 < len && chars[i + 1] == '|' {
                    current.push('|');
                    current.push('|');
                    i += 2;
                } else {
                    flush_non_empty(&mut segments, &mut current);
                    i += if i + 1 < len && chars[i + 1] == '&' {
                        2
                    } else {
                        1
                    };
                }
            }
            _ => {
                current.push(ch);
                i += 1;
            }
        }
    }

    flush_non_empty(&mut segments, &mut current);
    segments
}

/// 将单条简单命令按空白与引号切分为词元（保留引号内空白，剥离外层定界引号，同步处理 `$'...'`）。
pub(crate) fn tokenize_simple_command(raw: &str) -> Vec<String> {
    let chars: Vec<char> = raw.chars().collect();
    let len = chars.len();
    let mut i = 0usize;
    let mut tokens = Vec::new();
    let mut current = String::new();
    let mut has_token = false;
    let mut in_single = false;
    let mut in_double = false;

    while i < len {
        let ch = chars[i];
        if in_single {
            if ch == '\'' {
                in_single = false;
            } else {
                current.push(ch);
            }
            i += 1;
            continue;
        }
        if in_double {
            if ch == '\\' && i + 1 < len {
                let next = chars[i + 1];
                if next == '"' || next == '\\' || next == '$' || next == '`' {
                    current.push(next);
                } else {
                    current.push(ch);
                    current.push(next);
                }
                i += 2;
                continue;
            }
            if ch == '"' {
                in_double = false;
            } else {
                current.push(ch);
            }
            i += 1;
            continue;
        }

        if ch.is_whitespace() {
            if has_token {
                tokens.push(std::mem::take(&mut current));
                has_token = false;
            }
            i += 1;
            continue;
        }

        has_token = true;

        // 正确消费 `$'...'` 内的 `\'` 转义
        if ch == '$' && i + 1 < len && chars[i + 1] == '\'' {
            current.push('$');
            current.push('\'');
            i += 2;
            while i < len {
                let c = chars[i];
                current.push(c);
                if c == '\\' && i + 1 < len {
                    current.push(chars[i + 1]);
                    i += 2;
                    continue;
                }
                i += 1;
                if c == '\'' {
                    break;
                }
            }
            continue;
        }

        if ch == '\'' {
            in_single = true;
            i += 1;
            continue;
        }
        if ch == '"' {
            in_double = true;
            i += 1;
            continue;
        }
        if ch == '\\' && i + 1 < len {
            let next = chars[i + 1];
            // 保留 Windows 路径中的反斜杠（如 C:\*、\\.\PhysicalDrive0）不吞掉
            if next.is_whitespace() || matches!(next, ';' | '&' | '|' | '\'' | '"' | '$') {
                current.push(next);
                i += 2;
            } else {
                current.push(ch);
                i += 1;
            }
            continue;
        }
        current.push(ch);
        i += 1;
    }

    if has_token {
        tokens.push(current);
    }
    tokens
}
