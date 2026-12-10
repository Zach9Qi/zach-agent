//! `src-tauri/tests/` 共享 Rust 源码词法器与 `#[cfg(test)]` 过滤原语。
//!
//! 统一替代原分散在 `layering.rs`（3 套）与 `workspace_layering.rs`（1 套）的重复词法实现，
//! 为 G-01 / G-07 / G-08 / G-11 / G-12 及桌面壳边界守卫提供唯一真相源。

use std::path::{Path, PathBuf};

/// 词法单元分类（已剥离注释与字符字面量）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TokKind {
    Ident(String),
    StrLit(String),
    Punct(char),
}

/// 带 1-based 起始行号的词法单元。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Tok {
    pub line: usize,
    pub kind: TokKind,
}

fn try_parse_raw_string(chars: &[char], start: usize, line: &mut usize) -> Option<(usize, String)> {
    let mut i = if matches!(chars[start], 'b' | 'c') {
        start + 2
    } else {
        start + 1
    };
    let mut hashes = 0usize;
    while i < chars.len() && chars[i] == '#' {
        hashes += 1;
        i += 1;
    }
    if chars.get(i) != Some(&'"') {
        return None;
    }
    i += 1;
    let body_start = i;
    while i < chars.len() {
        if chars[i] == '\n' {
            *line += 1;
        }
        if chars[i] == '"' {
            let mut matched = 0usize;
            while matched < hashes && chars.get(i + 1 + matched) == Some(&'#') {
                matched += 1;
            }
            if matched == hashes {
                let body: String = chars[body_start..i].iter().collect();
                return Some((i + 1 + hashes, body));
            }
        }
        i += 1;
    }
    let body: String = chars[body_start..].iter().collect();
    Some((chars.len(), body))
}

fn skip_quoted_string(chars: &[char], start: usize, line: &mut usize) -> (usize, String) {
    let mut i = start;
    let mut body = String::new();
    while i < chars.len() {
        let ch = chars[i];
        if ch == '\n' {
            *line += 1;
        }
        if ch == '\\' && i + 1 < chars.len() {
            let next = chars[i + 1];
            if next == '\n' {
                *line += 1;
            }
            body.push(next);
            i += 2;
            continue;
        }
        i += 1;
        if ch == '"' {
            break;
        }
        body.push(ch);
    }
    (i, body)
}

fn char_literal_len(chars: &[char], start: usize) -> Option<usize> {
    match (chars.get(start + 1), chars.get(start + 2)) {
        (Some('\\'), Some(escaped)) if *escaped != '\n' => chars[start + 3..]
            .iter()
            .position(|&ch| ch == '\'' || ch == '\n')
            .and_then(|p| (chars[start + 3 + p] == '\'').then_some(p + 4)),
        (Some(ch), Some('\'')) if *ch != '\n' && *ch != '\'' => Some(3),
        _ => None,
    }
}

/// 剥离 `//` 行注释、嵌套 `/* ... */` 块注释与字符/字节字符字面量，
/// 产出带 1-based 行号的标识符、字符串字面量与标点 token 流。
pub fn tokenize(source: &str) -> Vec<Tok> {
    let chars: Vec<char> = source.chars().collect();
    let len = chars.len();
    let mut i = 0usize;
    let mut line = 1usize;
    let mut block_depth = 0usize;
    let mut out = Vec::new();

    while i < len {
        let c = chars[i];
        if c == '\n' {
            line += 1;
            i += 1;
            continue;
        }
        if block_depth > 0 {
            if c == '/' && chars.get(i + 1) == Some(&'*') {
                block_depth += 1;
                i += 2;
            } else if c == '*' && chars.get(i + 1) == Some(&'/') {
                block_depth -= 1;
                i += 2;
            } else {
                i += 1;
            }
            continue;
        }
        if c == '/' && chars.get(i + 1) == Some(&'/') {
            while i < len && chars[i] != '\n' {
                i += 1;
            }
            continue;
        }
        if c == '/' && chars.get(i + 1) == Some(&'*') {
            block_depth = 1;
            i += 2;
            continue;
        }
        if c == 'r' || (matches!(c, 'b' | 'c') && chars.get(i + 1) == Some(&'r')) {
            let start_line = line;
            if let Some((next_i, body)) = try_parse_raw_string(&chars, i, &mut line) {
                out.push(Tok {
                    line: start_line,
                    kind: TokKind::StrLit(body),
                });
                i = next_i;
                continue;
            }
        }
        if c == '"' || (matches!(c, 'b' | 'c') && chars.get(i + 1) == Some(&'"')) {
            let start_line = line;
            let content_start = if c == '"' { i + 1 } else { i + 2 };
            let (next_i, body) = skip_quoted_string(&chars, content_start, &mut line);
            out.push(Tok {
                line: start_line,
                kind: TokKind::StrLit(body),
            });
            i = next_i;
            continue;
        }
        if c == 'b'
            && chars.get(i + 1) == Some(&'\'')
            && let Some(skip) = char_literal_len(&chars, i + 1)
        {
            i += 1 + skip;
            continue;
        }
        if c == '\'' {
            if let Some(skip) = char_literal_len(&chars, i) {
                i += skip;
                continue;
            }
            out.push(Tok {
                line,
                kind: TokKind::Punct('\''),
            });
            i += 1;
            continue;
        }
        if c.is_whitespace() {
            i += 1;
            continue;
        }
        if c.is_alphanumeric() || c == '_' {
            let start = i;
            while i < len && (chars[i].is_alphanumeric() || chars[i] == '_') {
                i += 1;
            }
            out.push(Tok {
                line,
                kind: TokKind::Ident(chars[start..i].iter().collect()),
            });
            continue;
        }
        out.push(Tok {
            line,
            kind: TokKind::Punct(c),
        });
        i += 1;
    }

    out
}

/// 从 `open`（开括号 `[` / `(` / `{`）找到与之配对的闭括号下标；未配对返回 `toks.len()`。
pub fn matching_close(toks: &[Tok], open: usize) -> usize {
    let (left, right) = match toks[open].kind {
        TokKind::Punct('[') => ('[', ']'),
        TokKind::Punct('(') => ('(', ')'),
        _ => ('{', '}'),
    };
    let mut depth = 0usize;
    for (idx, tok) in toks.iter().enumerate().skip(open) {
        if tok.kind == TokKind::Punct(left) {
            depth += 1;
        } else if tok.kind == TokKind::Punct(right) {
            depth -= 1;
            if depth == 0 {
                return idx;
            }
        }
    }
    toks.len()
}

fn is_inner_cfg_test_attr(toks: &[Tok], i: usize) -> bool {
    toks[i].kind == TokKind::Punct('#')
        && toks
            .get(i + 1)
            .is_some_and(|t| t.kind == TokKind::Punct('!'))
        && toks
            .get(i + 2)
            .is_some_and(|t| t.kind == TokKind::Punct('['))
        && toks
            .get(i + 3)
            .is_some_and(|t| t.kind == TokKind::Ident("cfg".to_owned()))
        && toks
            .get(i + 4)
            .is_some_and(|t| t.kind == TokKind::Punct('('))
        && toks
            .get(i + 5)
            .is_some_and(|t| t.kind == TokKind::Ident("test".to_owned()))
        && toks
            .get(i + 6)
            .is_some_and(|t| t.kind == TokKind::Punct(')'))
        && toks
            .get(i + 7)
            .is_some_and(|t| t.kind == TokKind::Punct(']'))
}

fn is_cfg_test_attr(toks: &[Tok], i: usize) -> bool {
    toks[i].kind == TokKind::Punct('#')
        && toks
            .get(i + 1)
            .is_some_and(|t| t.kind == TokKind::Punct('['))
        && toks
            .get(i + 2)
            .is_some_and(|t| t.kind == TokKind::Ident("cfg".to_owned()))
        && toks
            .get(i + 3)
            .is_some_and(|t| t.kind == TokKind::Punct('('))
        && toks
            .get(i + 4)
            .is_some_and(|t| t.kind == TokKind::Ident("test".to_owned()))
        && toks
            .get(i + 5)
            .is_some_and(|t| t.kind == TokKind::Punct(')'))
        && toks
            .get(i + 6)
            .is_some_and(|t| t.kind == TokKind::Punct(']'))
}

const RUST_ITEM_KEYWORDS: &[&str] = &[
    "mod",
    "fn",
    "struct",
    "enum",
    "trait",
    "impl",
    "type",
    "const",
    "static",
    "use",
    "union",
    "extern",
    "async",
    "unsafe",
    "default",
    "macro_rules",
];

/// 判断 `#[cfg(test)]` 后紧跟的节点是否为顶层/模块/impl 级语法项（而非结构体字段、枚举变体或函数参数）。
fn starts_rust_item(toks: &[Tok], mut pos: usize) -> bool {
    if toks
        .get(pos)
        .is_some_and(|t| t.kind == TokKind::Ident("pub".to_owned()))
    {
        pos += 1;
        if toks.get(pos).is_some_and(|t| t.kind == TokKind::Punct('(')) {
            pos = matching_close(toks, pos).saturating_add(1);
        }
    }
    let Some(Tok {
        kind: TokKind::Ident(kw),
        ..
    }) = toks.get(pos)
    else {
        return false;
    };
    if !RUST_ITEM_KEYWORDS.contains(&kw.as_str()) {
        return false;
    }
    // 排除像 `type: String` 这样碰巧与关键字同名的结构体字段或函数参数。
    !toks
        .get(pos + 1)
        .is_some_and(|t| t.kind == TokKind::Punct(':'))
}

/// 过滤被 `#[cfg(test)]` 修饰的单个语法节点与顶层 `#![cfg(test)]` 文件，保留后续生产代码 token。
///
/// 对齐 `harness/bin/lib/arch.py` 的精密边界：区分项级 `#[cfg(test)]` 与结构体字段/枚举变体/函数参数级
/// `#[cfg(test)]`，在顶层 `,`/`)`/`]`/`}` 处准确停止而不吞掉外层后续生产代码。
pub fn strip_cfg_test_items(toks: Vec<Tok>) -> Vec<Tok> {
    let mut out = Vec::new();
    let mut brace_depth = 0usize;
    let mut i = 0usize;
    while i < toks.len() {
        if brace_depth == 0 && is_inner_cfg_test_attr(&toks, i) {
            return Vec::new();
        }
        if is_cfg_test_attr(&toks, i) {
            i += 7;
            while i + 1 < toks.len()
                && toks[i].kind == TokKind::Punct('#')
                && toks[i + 1].kind == TokKind::Punct('[')
            {
                i = matching_close(&toks, i + 1).saturating_add(1);
            }
            let is_item = starts_rust_item(&toks, i);
            let mut paren = 0usize;
            let mut bracket = 0usize;
            let mut angle = 0usize;
            while i < toks.len() {
                match toks[i].kind {
                    TokKind::Punct('(') => {
                        paren += 1;
                        i += 1;
                    }
                    TokKind::Punct(')') => {
                        if paren == 0 && bracket == 0 {
                            // 命中外层参数列表闭括号，不消费 `)`，保留给外层结构。
                            break;
                        }
                        paren = paren.saturating_sub(1);
                        i += 1;
                    }
                    TokKind::Punct('[') => {
                        bracket += 1;
                        i += 1;
                    }
                    TokKind::Punct(']') => {
                        if paren == 0 && bracket == 0 {
                            break;
                        }
                        bracket = bracket.saturating_sub(1);
                        i += 1;
                    }
                    TokKind::Punct('{') if paren == 0 && bracket == 0 => {
                        i = matching_close(&toks, i).saturating_add(1);
                        if !is_item && toks.get(i).is_some_and(|t| t.kind == TokKind::Punct(',')) {
                            i += 1;
                        }
                        break;
                    }
                    TokKind::Punct('}') if paren == 0 && bracket == 0 => {
                        // 命中外层结构体/枚举无尾逗号时的闭花括号，不消费 `}`。
                        break;
                    }
                    TokKind::Punct('<') if !is_item && paren == 0 && bracket == 0 => {
                        angle += 1;
                        i += 1;
                    }
                    TokKind::Punct('>') if !is_item && paren == 0 && bracket == 0 => {
                        let prev = i.checked_sub(1).map(|idx| &toks[idx].kind);
                        if prev == Some(&TokKind::Punct('=')) {
                            angle = 0;
                        } else if prev != Some(&TokKind::Punct('-')) {
                            angle = angle.saturating_sub(1);
                        }
                        i += 1;
                    }
                    TokKind::Punct(',') if !is_item && paren == 0 && bracket == 0 && angle == 0 => {
                        i += 1;
                        break;
                    }
                    TokKind::Punct(';')
                        if paren == 0 && bracket == 0 && (is_item || angle == 0) =>
                    {
                        i += 1;
                        break;
                    }
                    _ => {
                        i += 1;
                    }
                }
            }
            continue;
        }
        match toks[i].kind {
            TokKind::Punct('{') => brace_depth += 1,
            TokKind::Punct('}') => brace_depth = brace_depth.saturating_sub(1),
            _ => {}
        }
        out.push(toks[i].clone());
        i += 1;
    }
    out
}

/// 提取生产代码 token 流（已剥离注释、字符字面量与 `#[cfg(test)]` 项）。
pub fn prod_tokens(source: &str) -> Vec<Tok> {
    strip_cfg_test_items(tokenize(source))
}

/// 去掉注释与字符串字面量，合并连续 `::` 标点，产出 `(1-based 行号, token文本)` 列表。
pub fn code_tokens(source: &str) -> Vec<(usize, String)> {
    let toks = tokenize(source);
    let mut out = Vec::with_capacity(toks.len());
    let mut i = 0usize;
    while i < toks.len() {
        match &toks[i].kind {
            TokKind::StrLit(_) => {
                i += 1;
            }
            TokKind::Ident(id) => {
                out.push((toks[i].line, id.clone()));
                i += 1;
            }
            TokKind::Punct(':')
                if toks.get(i + 1).is_some_and(|next| {
                    next.line == toks[i].line && next.kind == TokKind::Punct(':')
                }) =>
            {
                out.push((toks[i].line, "::".to_owned()));
                i += 2;
            }
            TokKind::Punct(c) => {
                out.push((toks[i].line, c.to_string()));
                i += 1;
            }
        }
    }
    out
}

/// 递归列出目录下全部 `.rs` 文件（按路径排序）；目录不存在时返回空列表。
pub fn rust_files(dir: &Path) -> Vec<PathBuf> {
    let mut files = Vec::new();
    if !dir.is_dir() {
        return files;
    }
    for entry in std::fs::read_dir(dir).unwrap_or_else(|e| panic!("读取 {dir:?} 失败：{e}")) {
        let path = entry.expect("读取目录项失败").path();
        if path.is_dir() {
            files.extend(rust_files(&path));
        } else if path.extension().is_some_and(|ext| ext == "rs") {
            files.push(path);
        }
    }
    files.sort();
    files
}
