//! 原始命令级高危基线：Fork 炸弹与自递归管道后台函数检测。

use crate::{HighRiskCategory, HighRiskMatch};

pub(crate) fn detect_fork_bomb(raw: &str) -> Option<HighRiskMatch> {
    let compact: String = raw.chars().filter(|c| !c.is_whitespace()).collect();
    if compact.contains(":(){:|:&};:") || compact.contains("%0|%0") {
        return Some(HighRiskMatch {
            category: HighRiskCategory::ForkBomb,
            snippet: raw.trim().to_owned(),
            reason: "检测到 Fork 炸弹特征，已触发内置高危命令拦截基线".to_owned(),
        });
    }

    // 扫描命令中每一处 `{ ... }`，避免前置花括号扩展（如 `echo {1,2} && bomb() { ... }`）遮蔽后续函数定义。
    for (open_byte, _) in raw.match_indices('{') {
        let Some(close_byte) = find_matching_brace_byte(raw, open_byte) else {
            continue;
        };
        let prefix = &raw[..open_byte];
        let stmt_start = prefix
            .rfind([';', '\n', '\r', '&', '|'])
            .map_or(0, |pos| pos + 1);
        let header = prefix[stmt_start..].trim();
        let body = &raw[open_byte + 1..close_byte];
        if let Some(name) = extract_function_name(header)
            && !name.is_empty()
            && body.contains('|')
            && body.contains('&')
            && count_identifier_occurrences(body, name) >= 2
        {
            return Some(HighRiskMatch {
                category: HighRiskCategory::ForkBomb,
                snippet: raw[stmt_start..=close_byte].trim().to_owned(),
                reason: format!("检测到自递归管道后台 Fork 炸弹函数 `{name}`"),
            });
        }
    }

    None
}

fn find_matching_brace_byte(raw: &str, open_byte: usize) -> Option<usize> {
    let mut depth = 0usize;
    let mut in_single = false;
    let mut in_double = false;
    let mut escaped = false;

    for (rel, ch) in raw[open_byte..].char_indices() {
        if escaped {
            escaped = false;
            continue;
        }
        if in_single {
            if ch == '\'' {
                in_single = false;
            }
            continue;
        }
        if in_double {
            if ch == '\\' {
                escaped = true;
            } else if ch == '"' {
                in_double = false;
            }
            continue;
        }
        match ch {
            '\\' => escaped = true,
            '\'' => in_single = true,
            '"' => in_double = true,
            '{' => depth += 1,
            '}' => {
                depth = depth.saturating_sub(1);
                if depth == 0 {
                    return Some(open_byte + rel);
                }
            }
            _ => {}
        }
    }
    None
}

fn extract_function_name(header: &str) -> Option<&str> {
    if let Some(prefix) = header.strip_suffix("()") {
        let candidate = prefix.split_whitespace().last()?;
        return Some(candidate);
    }
    let parts: Vec<&str> = header.split_whitespace().collect();
    if parts.len() >= 2 && parts[0].eq_ignore_ascii_case("function") {
        let name = parts[1].trim_end_matches("()");
        if !name.is_empty() {
            return Some(name);
        }
    }
    None
}

fn count_identifier_occurrences(text: &str, ident: &str) -> usize {
    if ident.is_empty() {
        return 0;
    }
    let mut count = 0usize;
    let mut token = String::new();
    for ch in text.chars() {
        if ch.is_ascii_alphanumeric() || ch == '_' || ch == ':' {
            token.push(ch);
        } else {
            if token == ident {
                count += 1;
            }
            token.clear();
        }
    }
    if token == ident {
        count += 1;
    }
    count
}
