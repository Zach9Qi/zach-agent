//! `approval-policy` 反硬编码内置工具名结构测试（ADR-0003、ADR-0020 `G-11`）。
//!
//! 约束：`crates/approval-policy/src/` 全部生产代码不得出现任何内置工具名字面量
//! （`"file_read"`/`"file_list"`/`"file_write"`/`"file_edit"`/`"terminal_exec"`）或常量分支
//! （`TOOL_FILE_*`/`TOOL_TERMINAL_EXEC`/`TERMINAL_TOOL_NAME`）。

use std::path::{Path, PathBuf};

const BUILTIN_TOOL_LITERALS: &[&str] = &[
    "file_read",
    "file_list",
    "file_write",
    "file_edit",
    "terminal_exec",
];

#[derive(Debug, Clone, PartialEq, Eq)]
enum TokKind {
    Ident(String),
    StrLit(String),
    Punct(char),
}

#[derive(Debug, Clone)]
struct Tok {
    line: usize,
    kind: TokKind,
}

fn is_forbidden_tool_ident(ident: &str) -> bool {
    ident.starts_with("TOOL_FILE_")
        || ident == "TOOL_TERMINAL_EXEC"
        || ident == "TERMINAL_TOOL_NAME"
}

fn try_parse_raw_string(chars: &[char], start: usize, line: &mut usize) -> Option<(usize, String)> {
    let mut i = if chars[start] == 'b' {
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

/// 剥离 `//` 与嵌套 `/* ... */` 注释，保留标识符与字符串字面量原文供 `G-11` 检查。
fn tokenize_preserving_strings(source: &str) -> Vec<Tok> {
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
        if (c == 'r' || (c == 'b' && chars.get(i + 1) == Some(&'r')))
            && let Some((next_i, body)) = try_parse_raw_string(&chars, i, &mut line)
        {
            out.push(Tok {
                line,
                kind: TokKind::StrLit(body),
            });
            i = next_i;
            continue;
        }
        if c == '"' || (c == 'b' && chars.get(i + 1) == Some(&'"')) {
            let start_line = line;
            i += if c == 'b' { 2 } else { 1 };
            let mut body = String::new();
            while i < len {
                let ch = chars[i];
                if ch == '\n' {
                    line += 1;
                }
                if ch == '\\' && i + 1 < len {
                    let next = chars[i + 1];
                    if next == '\n' {
                        line += 1;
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
            out.push(Tok {
                line: start_line,
                kind: TokKind::StrLit(body),
            });
            continue;
        }
        if c == '\'' {
            let char_lit_len = match (chars.get(i + 1), chars.get(i + 2)) {
                (Some('\\'), _) => chars[i + 2..]
                    .iter()
                    .position(|&ch| ch == '\'' || ch == '\n')
                    .and_then(|p| (chars[i + 2 + p] == '\'').then_some(p + 3)),
                (Some(ch), Some('\'')) if *ch != '\n' => Some(3),
                _ => None,
            };
            if let Some(skip) = char_lit_len {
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

fn matching_close(toks: &[Tok], open: usize) -> usize {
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

fn prod_tokens(source: &str) -> Vec<Tok> {
    let toks = tokenize_preserving_strings(source);
    let mut out = Vec::new();
    let mut i = 0usize;
    while i < toks.len() {
        let is_cfg_test = toks[i].kind == TokKind::Punct('#')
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
                .is_some_and(|t| t.kind == TokKind::Punct(']'));
        if is_cfg_test {
            i += 7;
            while i + 1 < toks.len()
                && toks[i].kind == TokKind::Punct('#')
                && toks[i + 1].kind == TokKind::Punct('[')
            {
                i = matching_close(&toks, i + 1).saturating_add(1);
            }
            while i < toks.len() {
                if toks[i].kind == TokKind::Punct(';') {
                    i += 1;
                    break;
                }
                if toks[i].kind == TokKind::Punct('{') {
                    i = matching_close(&toks, i).saturating_add(1);
                    break;
                }
                i += 1;
            }
            continue;
        }
        out.push(toks[i].clone());
        i += 1;
    }
    out
}

fn find_hardcoded_builtin_tool_refs(source: &str) -> Vec<(usize, String)> {
    let mut hits = Vec::new();
    for tok in prod_tokens(source) {
        match tok.kind {
            TokKind::StrLit(s) if BUILTIN_TOOL_LITERALS.contains(&s.as_str()) => {
                hits.push((tok.line, format!("\"{s}\"")));
            }
            TokKind::Ident(id) if is_forbidden_tool_ident(&id) => {
                hits.push((tok.line, id));
            }
            _ => {}
        }
    }
    hits
}

fn rust_files(dir: &Path) -> Vec<PathBuf> {
    let mut files = Vec::new();
    for entry in std::fs::read_dir(dir).expect("读取目录失败") {
        let path = entry.expect("读取目录项失败").path();
        if path.is_dir() {
            files.extend(rust_files(&path));
        } else if path.extension().is_some_and(|e| e == "rs") {
            files.push(path);
        }
    }
    files.sort();
    files
}

#[test]
fn builtin_tool_hardcoding_detector_catches_violations_and_allows_clean_samples() {
    let bad = "\
fn check(name: &str) -> bool {
    let q = '\"';
    matches!(name, \"file_read\" | \"file_list\" | \"file_write\" | \"file_edit\" | \"terminal_exec\")
        || name == r#\"terminal_exec\"#
        || name == TOOL_FILE_READ
        || name == TOOL_TERMINAL_EXEC
        || name == TERMINAL_TOOL_NAME
}
";
    assert_eq!(
        find_hardcoded_builtin_tool_refs(bad),
        vec![
            (3, "\"file_read\"".to_owned()),
            (3, "\"file_list\"".to_owned()),
            (3, "\"file_write\"".to_owned()),
            (3, "\"file_edit\"".to_owned()),
            (3, "\"terminal_exec\"".to_owned()),
            (4, "\"terminal_exec\"".to_owned()),
            (5, "TOOL_FILE_READ".to_owned()),
            (6, "TOOL_TERMINAL_EXEC".to_owned()),
            (7, "TERMINAL_TOOL_NAME".to_owned()),
        ]
    );

    let clean = "\
// 注释里的 \"terminal_exec\" 与 TOOL_FILE_WRITE 不应误报
/* 块注释里的 \"file_read\" 与 TOOL_TERMINAL_EXEC 也不应误报 */
pub fn inspect(key: &str) -> bool {
    matches!(key, \"path\" | \"command\" | \"cwd\")
}
#[cfg(test)]
mod tests {
    const SAMPLE: &str = \"terminal_exec\";
    const OTHER: &str = \"file_write\";
}
";
    assert!(find_hardcoded_builtin_tool_refs(clean).is_empty());
}

#[test]
fn approval_policy_prod_sources_have_no_hardcoded_builtin_tool_names() {
    let src_dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
    let files = rust_files(&src_dir);
    assert!(!files.is_empty(), "approval-policy/src 文件列表不应为空");

    let mut offending = Vec::new();
    for file in files {
        let src = std::fs::read_to_string(&file).expect("读取源码失败");
        for (line, item) in find_hardcoded_builtin_tool_refs(&src) {
            offending.push(format!("{}:{line}: {item}", file.display()));
        }
    }
    assert!(
        offending.is_empty(),
        "crates/approval-policy/src 生产代码禁止硬编码内置工具名字面量或常量：{offending:#?}"
    );
}
