//! 语句分隔符切分、嵌套命令替换提取与命令组消费状态机。

use crate::LexParseIssue;

use super::{StatementSplitResult, flush_non_empty, push_unique_issue};

pub(crate) fn is_posix_line_comment_start(chars: &[char], i: usize) -> bool {
    chars[i] == '#'
        && (i == 0
            || chars[i - 1].is_whitespace()
            || matches!(chars[i - 1], ';' | '|' | '&' | '(' | ')'))
}

fn ends_with_posix_pipe(current: &str) -> bool {
    let trimmed = current.trim_end();
    trimmed.ends_with("|&") || (trimmed.ends_with('|') && !trimmed.ends_with("||"))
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

struct StatementSplitter<'a> {
    chars: &'a [char],
    idx: usize,
    in_single: bool,
    in_double: bool,
    current: String,
    statements: Vec<String>,
    subcommands: Vec<String>,
    parse_issues: Vec<LexParseIssue>,
}

impl<'a> StatementSplitter<'a> {
    fn new(chars: &'a [char]) -> Self {
        Self {
            chars,
            idx: 0,
            in_single: false,
            in_double: false,
            current: String::new(),
            statements: Vec::new(),
            subcommands: Vec::new(),
            parse_issues: Vec::new(),
        }
    }

    fn run(mut self) -> StatementSplitResult {
        while self.idx < self.chars.len() {
            if self.in_single {
                self.step_single_quote();
            } else if self.in_double {
                self.step_double_quote();
            } else {
                self.step_unquoted();
            }
        }

        if self.in_single {
            push_unique_issue(&mut self.parse_issues, LexParseIssue::UnclosedSingleQuote);
        }
        if self.in_double {
            push_unique_issue(&mut self.parse_issues, LexParseIssue::UnclosedDoubleQuote);
        }
        flush_non_empty(&mut self.statements, &mut self.current);

        StatementSplitResult {
            statements: self.statements,
            subcommands: self.subcommands,
            parse_issues: self.parse_issues,
        }
    }

    fn push_slice_and_record_sub(
        &mut self,
        start: usize,
        next_i: usize,
        extracted: Option<String>,
    ) {
        for c in &self.chars[start..next_i] {
            self.current.push(*c);
        }
        if let Some(sub) = extracted {
            self.subcommands.push(sub);
        }
        self.idx = next_i;
    }

    fn step_single_quote(&mut self) {
        let ch = self.chars[self.idx];
        self.current.push(ch);
        if ch == '\'' {
            self.in_single = false;
        }
        self.idx += 1;
    }

    fn step_double_quote(&mut self) {
        let i = self.idx;
        let len = self.chars.len();
        let ch = self.chars[i];

        if ch == '\\' {
            if i + 1 < len {
                self.current.push(ch);
                self.current.push(self.chars[i + 1]);
                self.idx = i + 2;
            } else {
                self.current.push(ch);
                push_unique_issue(&mut self.parse_issues, LexParseIssue::TrailingEscape);
                self.idx = i + 1;
            }
            return;
        }
        if ch == '"' {
            self.in_double = false;
            self.current.push(ch);
            self.idx = i + 1;
            return;
        }
        if ch == '$' && i + 1 < len && self.chars[i + 1] == '(' {
            let (next_i, extracted) =
                consume_paren_group(self.chars, i + 2, &mut self.parse_issues);
            self.push_slice_and_record_sub(i, next_i, extracted);
            return;
        }
        if ch == '`' {
            let (next_i, extracted) =
                consume_backtick_group(self.chars, i + 1, &mut self.parse_issues);
            self.push_slice_and_record_sub(i, next_i, extracted);
            return;
        }
        self.current.push(ch);
        self.idx = i + 1;
    }

    fn step_unquoted(&mut self) {
        if self.try_consume_quote_or_group() || self.try_consume_operator() {
            return;
        }
        let ch = self.chars[self.idx];
        self.current.push(ch);
        self.idx += 1;
    }

    fn try_consume_quote_or_group(&mut self) -> bool {
        let i = self.idx;
        let len = self.chars.len();
        let ch = self.chars[i];

        // POSIX 词首行注释 `# ...` 跳过至行尾（保留换行作为语句分隔符，排除 `{` 以免误伤 `${#var}` 与 `{#1,#2}`）
        if is_posix_line_comment_start(self.chars, i) {
            let mut next = i + 1;
            while next < len && !matches!(self.chars[next], '\n' | '\r') {
                next += 1;
            }
            self.idx = next;
            return true;
        }

        if ch == '$' && i + 1 < len && self.chars[i + 1] == '\'' {
            // ANSI-C quoting ($'...') 可用 \xHH / \uHHHH 混淆任意命令名
            push_unique_issue(&mut self.parse_issues, LexParseIssue::AnsiCQuoting);
            self.idx =
                consume_ansi_c_quote(self.chars, i, &mut self.current, &mut self.parse_issues);
            return true;
        }
        if ch == '\'' {
            self.in_single = true;
            self.current.push(ch);
            self.idx = i + 1;
            return true;
        }
        if ch == '"' {
            self.in_double = true;
            self.current.push(ch);
            self.idx = i + 1;
            return true;
        }
        if ch == '\\' {
            if i + 1 < len {
                self.current.push(ch);
                self.current.push(self.chars[i + 1]);
                self.idx = i + 2;
            } else {
                self.current.push(ch);
                push_unique_issue(&mut self.parse_issues, LexParseIssue::TrailingEscape);
                self.idx = i + 1;
            }
            return true;
        }
        // 命令替换 $(...) 或算术展开 $((...))
        if ch == '$' && i + 1 < len && self.chars[i + 1] == '(' {
            let (next_i, extracted) =
                consume_paren_group(self.chars, i + 2, &mut self.parse_issues);
            self.push_slice_and_record_sub(i, next_i, extracted);
            return true;
        }
        // 进程替换 <(...) / >(...)
        if (ch == '<' || ch == '>') && i + 1 < len && self.chars[i + 1] == '(' {
            let (next_i, extracted) =
                consume_paren_group(self.chars, i + 2, &mut self.parse_issues);
            self.push_slice_and_record_sub(i, next_i, extracted);
            return true;
        }
        // 独立子壳命令组 `(...)`（位于语句或管道段开头，整块消费以保留内部管道/分隔符供递归展开）
        if ch == '(' && at_command_group_position(&self.current) {
            let (next_i, _) = consume_paren_group(self.chars, i + 1, &mut self.parse_issues);
            self.push_slice_and_record_sub(i, next_i, None);
            return true;
        }
        // 花括号命令组 `{ ...; }`（位于语句或管道段开头，避免误消费 `echo {1,2}` 类参数花括号扩展）
        if ch == '{' && at_command_group_position(&self.current) {
            let (next_i, _) = consume_brace_group(self.chars, i + 1, &mut self.parse_issues);
            self.push_slice_and_record_sub(i, next_i, None);
            return true;
        }
        // 反引号命令替换 `...`
        if ch == '`' {
            let (next_i, extracted) =
                consume_backtick_group(self.chars, i + 1, &mut self.parse_issues);
            self.push_slice_and_record_sub(i, next_i, extracted);
            return true;
        }
        false
    }

    fn try_consume_operator(&mut self) -> bool {
        let i = self.idx;
        let len = self.chars.len();
        let ch = self.chars[i];

        // 语句分隔符：分号或非跨行管道续行的换行
        if ch == ';' {
            flush_non_empty(&mut self.statements, &mut self.current);
            self.idx = i + 1;
            return true;
        }
        if ch == '\n' || ch == '\r' {
            if ends_with_posix_pipe(&self.current) {
                self.current.push(' ');
            } else {
                flush_non_empty(&mut self.statements, &mut self.current);
            }
            self.idx = i + 1;
            return true;
        }

        // 管道 / 逻辑或：区分 `||`（语句分隔）、`|&`（管道合并 stderr）与 `|`（管道）
        if ch == '|' {
            if i + 1 < len && self.chars[i + 1] == '|' {
                flush_non_empty(&mut self.statements, &mut self.current);
                self.idx = i + 2;
            } else if i + 1 < len && self.chars[i + 1] == '&' {
                self.current.push('|');
                self.current.push('&');
                self.idx = i + 2;
            } else {
                self.current.push('|');
                self.idx = i + 1;
            }
            return true;
        }

        // 合法文件描述符重定向 `>&` / `<&`（如 `2>&1`、`1>&2`、`>&2`、`0<&3`、`>&-`）：绝不拆 `&`
        if (ch == '>' || ch == '<') && i + 1 < len && self.chars[i + 1] == '&' {
            self.current.push(ch);
            self.current.push('&');
            self.idx = i + 2;
            return true;
        }

        // `&` 家族：`&&`（语句分隔）、`&>>`/`&>`（合法重定向，不切分）、其余独立 `&`（语句分隔！）
        if ch == '&' {
            if i + 1 < len && self.chars[i + 1] == '&' {
                flush_non_empty(&mut self.statements, &mut self.current);
                self.idx = i + 2;
            } else if i + 1 < len && self.chars[i + 1] == '>' {
                self.current.push('&');
                self.current.push('>');
                let mut next = i + 2;
                if next < len && self.chars[next] == '>' {
                    self.current.push('>');
                    next += 1;
                }
                self.idx = next;
            } else {
                // 未加引号的独立 `&`（POSIX 后台执行或 cmd 命令连接符）：必须切分语句！
                flush_non_empty(&mut self.statements, &mut self.current);
                self.idx = i + 1;
            }
            return true;
        }

        false
    }
}

pub(crate) fn split_statements_and_extract_subs(raw: &str) -> StatementSplitResult {
    let chars: Vec<char> = raw.chars().collect();
    StatementSplitter::new(&chars).run()
}

/// 消费自 `start`（指向 `$` 且 `chars[start + 1] == '\''`）开始的 ANSI-C 引号字面量，
/// 正确跳过内部的 `\'` 与 `\\` 转义，避免破坏后续引号边界。
fn consume_ansi_c_quote(
    chars: &[char],
    start: usize,
    out: &mut String,
    parse_issues: &mut Vec<LexParseIssue>,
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
        push_unique_issue(parse_issues, LexParseIssue::UnclosedSingleQuote);
    }
    i
}

/// 消费自 `start`（紧跟 `$(` / `<(` / `>(` / `(` 之后）起至配对 `)` 为止的分组内容。
fn consume_paren_group(
    chars: &[char],
    start: usize,
    parse_issues: &mut Vec<LexParseIssue>,
) -> (usize, Option<String>) {
    consume_delimited_group(chars, start, '(', ')', parse_issues)
}

/// 消费自 `start`（紧跟 `{` 之后）起至配对 `}` 为止的命令组内容。
fn consume_brace_group(
    chars: &[char],
    start: usize,
    parse_issues: &mut Vec<LexParseIssue>,
) -> (usize, Option<String>) {
    consume_delimited_group(chars, start, '{', '}', parse_issues)
}

fn consume_delimited_group(
    chars: &[char],
    start: usize,
    open: char,
    close: char,
    parse_issues: &mut Vec<LexParseIssue>,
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
        if is_posix_line_comment_start(chars, i) {
            while i < len && !matches!(chars[i], '\n' | '\r') {
                content.push(chars[i]);
                i += 1;
            }
            continue;
        }
        if ch == '$' && i + 1 < len && chars[i + 1] == '\'' {
            push_unique_issue(parse_issues, LexParseIssue::AnsiCQuoting);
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

    push_unique_issue(parse_issues, LexParseIssue::UnclosedSubstitution);
    (len, Some(content))
}

/// 消费自 `start`（紧跟开反引号 `` ` `` 之后）起至配对闭反引号为止的内容。
fn consume_backtick_group(
    chars: &[char],
    start: usize,
    parse_issues: &mut Vec<LexParseIssue>,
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

    push_unique_issue(parse_issues, LexParseIssue::UnclosedSubstitution);
    (len, Some(content))
}
