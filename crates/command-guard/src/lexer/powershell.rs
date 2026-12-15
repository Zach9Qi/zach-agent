//! PowerShell 5.1 / 7 专用词法器：分组/子表达式消费与语句切分。
//!
//! 严格遵循 PowerShell 真实词法语义（D-006 / T-165）：
//! - 反斜杠 `\` 永远为普通字面字符，不转义 `;`、`|`、`"` 或换行；
//! - 唯一转义字符为反引号 `` ` ``（引号外兼作 `` `\n `` / `` `\r\n `` 行续行符）；
//! - 统一识别 ASCII 与 Unicode 智能单/双引号族，支持 Here-String、`<# ... #>` 块注释与 `#` 行注释；
//! - 保留行尾单 `|` 跨行管道续行与管道后 `&`/`.` 调用符；
//! - 仅对非外层命令组位置的分组/子表达式入队 `subcommands`，避免嵌套括号触发指数级重复递归。

use crate::LexParseIssue;

use super::powershell_scan::{
    consume_here_string, consume_ps_var_braces, is_ps_double_quote, is_ps_line_comment_start,
    is_ps_single_quote, skip_ps_block_comment, skip_ps_line_comment, try_start_here_string,
};
use super::{StatementSplitResult, flush_non_empty, push_unique_issue};

const MAX_LEX_NESTING: usize = 32;

fn at_ps_call_position(current: &str) -> bool {
    let trimmed = current.trim_end();
    if trimmed.is_empty() || trimmed.ends_with('|') {
        return true;
    }
    let after_pipe = trimmed.rsplit_once('|').map_or(trimmed, |(_, r)| r).trim();
    !after_pipe.is_empty() && after_pipe.split_whitespace().all(|tok| tok == "!")
}

fn at_ps_group_position(current: &str) -> bool {
    let trimmed = current.trim_end();
    if trimmed.is_empty() || trimmed.ends_with('|') {
        return true;
    }
    let after_pipe = trimmed.rsplit_once('|').map_or(trimmed, |(_, r)| r).trim();
    !after_pipe.is_empty()
        && after_pipe
            .split_whitespace()
            .all(|tok| matches!(tok, "!" | "&" | "."))
}

fn ends_with_single_pipe(current: &str) -> bool {
    let trimmed = current.trim_end();
    trimmed.ends_with('|') && !trimmed.ends_with("||")
}

/// 跳过引号外注释、Here-String、`${...}` 变量定界与反引号转义，若命中则将原切片追加到 `out` 并返回新下标。
pub(super) fn try_copy_ps_trivia_or_escape(
    chars: &[char],
    i: usize,
    out: &mut String,
    issues: Option<&mut Vec<LexParseIssue>>,
    replace_block_comment_with_space: bool,
) -> Option<usize> {
    let ch = chars[i];
    if ch == '<' && chars.get(i + 1) == Some(&'#') {
        let (next_i, _) = skip_ps_block_comment(chars, i);
        if replace_block_comment_with_space {
            out.push(' ');
        } else {
            out.extend(&chars[i..next_i]);
        }
        return Some(next_i);
    }
    if is_ps_line_comment_start(chars, i) {
        let next_i = skip_ps_line_comment(chars, i);
        if !replace_block_comment_with_space {
            out.extend(&chars[i..next_i]);
        }
        return Some(next_i);
    }
    if let Some((is_double, body_start)) = try_start_here_string(chars, i) {
        let (next_i, _) = consume_here_string(chars, body_start, is_double, None, issues);
        out.extend(&chars[i..next_i]);
        return Some(next_i);
    }
    if ch == '$' && chars.get(i + 1) == Some(&'{') {
        let next_i = consume_ps_var_braces(chars, i);
        out.extend(&chars[i..next_i]);
        return Some(next_i);
    }
    if ch == '`' && i + 1 < chars.len() {
        out.push(ch);
        out.push(chars[i + 1]);
        return Some(i + 2);
    }
    None
}

/// 在单引号/双引号族内部推进一拍并追加字符到 `out`；若当前处于引号内返回 `Some(next_i)`。
pub(super) fn step_ps_quoted_slice(
    chars: &[char],
    i: usize,
    in_single: &mut bool,
    in_double: &mut bool,
    nest_depth: usize,
    out: &mut String,
    issues: Option<&mut Vec<LexParseIssue>>,
) -> Option<usize> {
    let ch = chars[i];
    if *in_single {
        out.push(ch);
        if is_ps_single_quote(ch) {
            if chars.get(i + 1).is_some_and(|&n| is_ps_single_quote(n)) {
                out.push(chars[i + 1]);
                return Some(i + 2);
            }
            *in_single = false;
        }
        return Some(i + 1);
    }
    if *in_double {
        if ch == '`' && i + 1 < chars.len() {
            out.push(ch);
            out.push(chars[i + 1]);
            return Some(i + 2);
        }
        if ch == '$' && chars.get(i + 1) == Some(&'(') {
            let (next_i, _, _) =
                consume_ps_delimited(chars, i + 2, '(', ')', nest_depth + 1, issues);
            out.extend(&chars[i..next_i]);
            return Some(next_i);
        }
        out.push(ch);
        if is_ps_double_quote(ch) {
            if chars.get(i + 1).is_some_and(|&n| is_ps_double_quote(n)) {
                out.push(chars[i + 1]);
                return Some(i + 2);
            }
            *in_double = false;
        }
        return Some(i + 1);
    }
    None
}

pub(crate) fn consume_ps_delimited(
    chars: &[char],
    start: usize,
    open: char,
    close: char,
    nest_depth: usize,
    mut issues: Option<&mut Vec<LexParseIssue>>,
) -> (usize, String, bool) {
    if nest_depth > MAX_LEX_NESTING {
        if let Some(issue_vec) = issues {
            push_unique_issue(issue_vec, LexParseIssue::RecursionLimitExceeded);
        }
        return (chars.len(), chars[start..].iter().collect(), false);
    }
    let len = chars.len();
    let mut i = start;
    let mut depth = 1usize;
    let mut in_single = false;
    let mut in_double = false;
    let mut content = String::new();

    while i < len {
        if let Some(next_i) = step_ps_quoted_slice(
            chars,
            i,
            &mut in_single,
            &mut in_double,
            nest_depth,
            &mut content,
            issues.as_deref_mut(),
        ) {
            i = next_i;
            continue;
        }
        if let Some(next_i) =
            try_copy_ps_trivia_or_escape(chars, i, &mut content, issues.as_deref_mut(), false)
        {
            i = next_i;
            continue;
        }
        let ch = chars[i];
        if is_ps_single_quote(ch) {
            in_single = true;
            content.push(ch);
            i += 1;
            continue;
        }
        if is_ps_double_quote(ch) {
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
                return (i, content, true);
            }
            content.push(ch);
            continue;
        }
        content.push(ch);
        i += 1;
    }

    if let Some(issue_vec) = issues {
        push_unique_issue(issue_vec, LexParseIssue::UnclosedSubstitution);
    }
    (len, content, false)
}

struct PsStatementSplitter<'a> {
    chars: &'a [char],
    idx: usize,
    in_single: bool,
    in_double: bool,
    current: String,
    statements: Vec<String>,
    subcommands: Vec<String>,
    parse_issues: Vec<LexParseIssue>,
}

impl<'a> PsStatementSplitter<'a> {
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

    fn push_slice(&mut self, start: usize, end: usize) {
        self.current.extend(&self.chars[start..end]);
        self.idx = end;
    }

    fn step_single_quote(&mut self) {
        let ch = self.chars[self.idx];
        self.current.push(ch);
        if is_ps_single_quote(ch) {
            if self
                .chars
                .get(self.idx + 1)
                .is_some_and(|&n| is_ps_single_quote(n))
            {
                self.current.push(self.chars[self.idx + 1]);
                self.idx += 2;
                return;
            }
            self.in_single = false;
        }
        self.idx += 1;
    }

    fn step_double_quote(&mut self) {
        let i = self.idx;
        let ch = self.chars[i];
        if ch == '`' {
            if i + 1 < self.chars.len() {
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
        if is_ps_double_quote(ch) {
            self.current.push(ch);
            if self
                .chars
                .get(i + 1)
                .is_some_and(|&n| is_ps_double_quote(n))
            {
                self.current.push(self.chars[i + 1]);
                self.idx = i + 2;
                return;
            }
            self.in_double = false;
            self.idx = i + 1;
            return;
        }
        if ch == '$' && self.chars.get(i + 1) == Some(&'(') {
            let (next_i, extracted, _) =
                consume_ps_delimited(self.chars, i + 2, '(', ')', 0, Some(&mut self.parse_issues));
            self.push_slice(i, next_i);
            self.subcommands.push(extracted);
            return;
        }
        self.current.push(ch);
        self.idx = i + 1;
    }

    fn step_unquoted(&mut self) {
        if self.try_consume_comment_or_quote()
            || self.try_consume_group()
            || self.try_consume_operator()
        {
            return;
        }
        self.current.push(self.chars[self.idx]);
        self.idx += 1;
    }

    fn try_consume_comment_or_quote(&mut self) -> bool {
        let i = self.idx;
        let ch = self.chars[i];

        if ch == '<' && self.chars.get(i + 1) == Some(&'#') {
            let (next_i, closed) = skip_ps_block_comment(self.chars, i);
            if !closed {
                push_unique_issue(&mut self.parse_issues, LexParseIssue::UnclosedBlockComment);
            }
            self.current.push(' ');
            self.idx = next_i;
            return true;
        }
        if is_ps_line_comment_start(self.chars, i) {
            self.idx = skip_ps_line_comment(self.chars, i);
            return true;
        }
        if let Some((is_double, body_start)) = try_start_here_string(self.chars, i) {
            let (next_i, _) = consume_here_string(
                self.chars,
                body_start,
                is_double,
                Some(&mut self.subcommands),
                Some(&mut self.parse_issues),
            );
            self.push_slice(i, next_i);
            return true;
        }
        if is_ps_single_quote(ch) {
            self.in_single = true;
            self.current.push(ch);
            self.idx = i + 1;
            return true;
        }
        if is_ps_double_quote(ch) {
            self.in_double = true;
            self.current.push(ch);
            self.idx = i + 1;
            return true;
        }
        if ch == '`' {
            match self.chars.get(i + 1) {
                Some(&'\r') => {
                    self.current.push(' ');
                    self.idx = if self.chars.get(i + 2) == Some(&'\n') {
                        i + 3
                    } else {
                        i + 2
                    };
                }
                Some(&'\n') => {
                    self.current.push(' ');
                    self.idx = i + 2;
                }
                Some(&next) => {
                    self.current.push('`');
                    self.current.push(next);
                    self.idx = i + 2;
                }
                None => {
                    self.current.push('`');
                    push_unique_issue(&mut self.parse_issues, LexParseIssue::TrailingEscape);
                    self.idx = i + 1;
                }
            }
            return true;
        }
        false
    }

    fn try_consume_group(&mut self) -> bool {
        let i = self.idx;
        let ch = self.chars[i];

        if ch == '$' && self.chars.get(i + 1) == Some(&'{') {
            let next_i = consume_ps_var_braces(self.chars, i);
            self.push_slice(i, next_i);
            return true;
        }
        let is_outer_group_pos = at_ps_group_position(&self.current);
        if matches!(ch, '$' | '@') && self.chars.get(i + 1) == Some(&'(') {
            let (next_i, extracted, _) =
                consume_ps_delimited(self.chars, i + 2, '(', ')', 0, Some(&mut self.parse_issues));
            self.push_slice(i, next_i);
            if !is_outer_group_pos {
                self.subcommands.push(extracted);
            }
            return true;
        }
        if ch == '(' {
            let (next_i, extracted, _) =
                consume_ps_delimited(self.chars, i + 1, '(', ')', 0, Some(&mut self.parse_issues));
            self.push_slice(i, next_i);
            if !is_outer_group_pos {
                self.subcommands.push(extracted);
            }
            return true;
        }
        if ch == '{' {
            let (next_i, extracted, _) =
                consume_ps_delimited(self.chars, i + 1, '{', '}', 0, Some(&mut self.parse_issues));
            self.push_slice(i, next_i);
            if !is_outer_group_pos {
                self.subcommands.push(extracted);
            }
            return true;
        }
        false
    }

    fn try_consume_operator(&mut self) -> bool {
        let i = self.idx;
        let len = self.chars.len();
        let ch = self.chars[i];

        if ch == ';' {
            flush_non_empty(&mut self.statements, &mut self.current);
            self.idx = i + 1;
            return true;
        }
        if matches!(ch, '\n' | '\r') {
            if ends_with_single_pipe(&self.current) {
                // PowerShell 行尾管道符 `|` 后换行属于跨行管道续行，不得切断管道语句
                self.current.push(' ');
            } else {
                flush_non_empty(&mut self.statements, &mut self.current);
            }
            self.idx = i + 1;
            return true;
        }
        if ch == '|' {
            if self.chars.get(i + 1) == Some(&'|') {
                flush_non_empty(&mut self.statements, &mut self.current);
                self.idx = i + 2;
            } else {
                self.current.push('|');
                self.idx = i + 1;
            }
            return true;
        }
        if matches!(ch, '>' | '<') && self.chars.get(i + 1) == Some(&'&') {
            self.current.push(ch);
            self.current.push('&');
            self.idx = i + 2;
            return true;
        }
        if ch == '&' {
            if self.chars.get(i + 1) == Some(&'&') {
                flush_non_empty(&mut self.statements, &mut self.current);
                self.idx = i + 2;
            } else if self.chars.get(i + 1) == Some(&'>') {
                self.current.push('&');
                self.current.push('>');
                let mut next = i + 2;
                if next < len && self.chars[next] == '>' {
                    self.current.push('>');
                    next += 1;
                }
                self.idx = next;
            } else if at_ps_call_position(&self.current) {
                self.current.push('&');
                self.idx = i + 1;
            } else {
                flush_non_empty(&mut self.statements, &mut self.current);
                self.idx = i + 1;
            }
            return true;
        }
        false
    }
}

pub(crate) fn split_powershell_statements_and_extract_subs(raw: &str) -> StatementSplitResult {
    let chars: Vec<char> = raw.chars().collect();
    PsStatementSplitter::new(&chars).run()
}
