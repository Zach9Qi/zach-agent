//! Trace 工具调用记录落盘前的密钥脱敏（ADR-0008 第 5 节）。
//!
//! 三层规则：JSON 敏感键整值替换、字符串内联凭据清洗、多模态边界保留。
//! 扫描全部按 ASCII 字节进行：分隔符与键名均为 ASCII，UTF-8 多字节序列的每个字节都 ≥ 0x80，
//! 因此在 ASCII 位置切片总是落在字符边界上，非 ASCII 文本原样保留。

use std::collections::HashSet;
use std::fmt;

use agent_core::{ImageSource, ToolOutput, ToolResultContent, TraceToolRecord};
use serde::de::{self, Deserialize, Deserializer, MapAccess, SeqAccess, Visitor};
use serde_json::Value;

/// 敏感值统一替换文本。
pub(crate) const REDACTED: &str = "[REDACTED]";

/// 归一化（小写、去掉 `-`/`_`）后的敏感键后缀。
///
/// ADR-0008 列出的 16 个键名归一化后全部以其中之一结尾；按后缀匹配额外覆盖
/// `db_password`、`github_token`、`aws_secret` 这类带前缀的变体，宁可多擦不漏擦。
const SENSITIVE_KEY_SUFFIXES: [&str; 10] = [
    "apikey",
    "authorization",
    "token",
    "secret",
    "password",
    "passwd",
    "privatekey",
    "credential",
    "credentials",
    "accesskey",
];

/// 高置信度的凭据前缀（区分大小写），其后至少跟 `MIN_TOKEN_BODY` 个令牌字符才视为密钥。
const TOKEN_PREFIXES: [&str; 11] = [
    "sk-ant-",
    "sk-",
    "github_pat_",
    "ghp_",
    "gho_",
    "ghu_",
    "ghs_",
    "ghr_",
    "AIza",
    "AKIA",
    "ASIA",
];

/// 前缀后的最短令牌长度，避免把 `sk-learn` 这类普通词当成密钥。
const MIN_TOKEN_BODY: usize = 8;

/// `Authorization` 值里常见的认证方案词，真正的凭据在它之后。
const AUTH_SCHEMES: [&str; 6] = ["bearer", "basic", "digest", "token", "negotiate", "apikey"];

/// 返回脱敏后的副本；调用方传入的记录保持不变。
pub(crate) fn redact_tool_record(record: &TraceToolRecord) -> TraceToolRecord {
    let mut arguments = record.arguments.clone();
    redact_value(&mut arguments);
    TraceToolRecord {
        tool_use_id: record.tool_use_id.clone(),
        tool_name: record.tool_name.clone(),
        arguments,
        output: redact_output(&record.output),
        duration_ms: record.duration_ms,
    }
}

fn redact_output(output: &ToolOutput) -> ToolOutput {
    let content = output
        .content
        .iter()
        .map(|item| match item {
            ToolResultContent::Text(text) => ToolResultContent::Text(redact_tool_text(text)),
            ToolResultContent::Image(ImageSource::Url { url }) => {
                ToolResultContent::Image(ImageSource::Url {
                    url: redact_text(url),
                })
            }
            // Base64 图片数据原样保留：内联规则可能误命中 Base64 字母表里的 `AKIA` 等片段。
            ToolResultContent::Image(image @ ImageSource::Base64 { .. }) => {
                ToolResultContent::Image(image.clone())
            }
        })
        .collect();
    ToolOutput {
        content,
        is_error: output.is_error,
    }
}

/// 工具文本若本身是 JSON 对象/数组，先在解析后的结构上脱敏：内联规则作用于反转义后的字符串值，
/// 结果仍是合法 JSON。没有任何替换时原样返回原文，避免无谓地重排键序、改写空白与大整数精度。
///
/// 例外是含重复键的文本：解析结果只保留最后一个值，前面被丢掉的值没有经过脱敏，
/// 原样返回会把其中的明文带进数据库，因此改为输出解析后的结构。
fn redact_tool_text(text: &str) -> String {
    let trimmed = text.trim_start();
    if (trimmed.starts_with('{') || trimmed.starts_with('['))
        && let Ok(mut value) = serde_json::from_str::<Value>(text)
    {
        if !redact_value(&mut value) && !has_duplicate_keys(text) {
            return text.to_owned();
        }
        let rendered = if text.contains('\n') {
            serde_json::to_string_pretty(&value)
        } else {
            serde_json::to_string(&value)
        };
        if let Ok(rendered) = rendered {
            return rendered;
        }
    }
    redact_text(text)
}

/// 文本作为 JSON 是否含有同一对象内的重复键（调用方已确认文本可整体解析）。
fn has_duplicate_keys(text: &str) -> bool {
    serde_json::from_str::<DuplicateKeyCheck>(text).is_err()
}

/// 只做遍历的反序列化目标：遇到同一对象内的重复键即报错，不保存任何值。
struct DuplicateKeyCheck;

impl<'de> Deserialize<'de> for DuplicateKeyCheck {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        deserializer.deserialize_any(DuplicateKeyVisitor)
    }
}

struct DuplicateKeyVisitor;

impl<'de> Visitor<'de> for DuplicateKeyVisitor {
    type Value = DuplicateKeyCheck;

    fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("任意 JSON 值")
    }

    fn visit_bool<E: de::Error>(self, _: bool) -> Result<Self::Value, E> {
        Ok(DuplicateKeyCheck)
    }

    fn visit_i64<E: de::Error>(self, _: i64) -> Result<Self::Value, E> {
        Ok(DuplicateKeyCheck)
    }

    fn visit_u64<E: de::Error>(self, _: u64) -> Result<Self::Value, E> {
        Ok(DuplicateKeyCheck)
    }

    fn visit_f64<E: de::Error>(self, _: f64) -> Result<Self::Value, E> {
        Ok(DuplicateKeyCheck)
    }

    fn visit_str<E: de::Error>(self, _: &str) -> Result<Self::Value, E> {
        Ok(DuplicateKeyCheck)
    }

    fn visit_unit<E: de::Error>(self) -> Result<Self::Value, E> {
        Ok(DuplicateKeyCheck)
    }

    fn visit_seq<A: SeqAccess<'de>>(self, mut seq: A) -> Result<Self::Value, A::Error> {
        while seq.next_element::<DuplicateKeyCheck>()?.is_some() {}
        Ok(DuplicateKeyCheck)
    }

    fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> Result<Self::Value, A::Error> {
        let mut seen = HashSet::new();
        while let Some(key) = map.next_key::<String>()? {
            if !seen.insert(key) {
                return Err(de::Error::custom("重复键"));
            }
            map.next_value::<DuplicateKeyCheck>()?;
        }
        Ok(DuplicateKeyCheck)
    }
}

/// 递归脱敏 JSON：敏感键的非 `null` 值整体替换，键名与其余字符串做内联清洗；返回是否发生替换。
pub(crate) fn redact_value(value: &mut Value) -> bool {
    match value {
        Value::Object(map) => {
            // HAR / 请求头列表 `{"name": "Authorization", "value": "..."}`：敏感名落在兄弟字段里。
            let sensitive_pair = ["name", "key", "header"].iter().any(|field| {
                map.get(*field)
                    .and_then(Value::as_str)
                    .is_some_and(is_sensitive_key)
            });
            let mut changed = false;
            for (key, mut child) in std::mem::take(map) {
                let sensitive = is_sensitive_key(&key) || (sensitive_pair && key == "value");
                if sensitive && !child.is_null() {
                    changed |= child.as_str() != Some(REDACTED);
                    child = Value::String(REDACTED.to_owned());
                } else {
                    changed |= redact_value(&mut child);
                }
                // 键名本身也可能携带凭据，例如以带口令的仓库 URL 为键的检查结果。
                let mut new_key = redact_text(&key);
                changed |= new_key != key;
                // 两个不同的键清洗后可能相同，追加序号避免静默覆盖另一条内容。
                if map.contains_key(&new_key) {
                    let base = new_key;
                    let mut n = 2_usize;
                    new_key = loop {
                        let candidate = format!("{base}#{n}");
                        if !map.contains_key(&candidate) {
                            break candidate;
                        }
                        n += 1;
                    };
                    changed = true;
                }
                map.insert(new_key, child);
            }
            changed
        }
        Value::Array(items) => {
            let mut changed = redact_argv_pairs(items);
            for item in items.iter_mut() {
                changed |= redact_value(item);
            }
            changed
        }
        Value::String(text) => {
            let redacted = redact_text(text);
            let changed = redacted != *text;
            *text = redacted;
            changed
        }
        Value::Null | Value::Bool(_) | Value::Number(_) => false,
    }
}

/// argv 数组 `["--password", "hunter2"]`：选项与值分属两个元素，逐元素的文本规则都匹配不上。
fn redact_argv_pairs(items: &mut [Value]) -> bool {
    let mut changed = false;
    for i in 1..items.len() {
        let is_sensitive_flag = items[i - 1].as_str().is_some_and(|flag| {
            flag.starts_with('-') && !flag.contains('=') && is_sensitive_key(flag)
        });
        let is_value = items[i]
            .as_str()
            .is_some_and(|v| !v.starts_with('-') && v != REDACTED);
        if is_sensitive_flag && is_value {
            items[i] = Value::String(REDACTED.to_owned());
            changed = true;
        }
    }
    changed
}

pub(crate) fn is_sensitive_key(key: &str) -> bool {
    let normalized: String = key
        .chars()
        .filter(|c| *c != '-' && *c != '_')
        .map(|c| c.to_ascii_lowercase())
        .collect();
    SENSITIVE_KEY_SUFFIXES
        .iter()
        .any(|suffix| normalized.ends_with(suffix))
}

/// `redact_text` 迭代到不动点的轮数上限；每轮只把非占位符片段换成占位符，实际 1～2 轮即收敛。
const MAX_PASSES: usize = 8;

/// 对任意字符串执行全部内联凭据清洗规则；对已脱敏文本幂等。
///
/// 各规则会互相影响（键值替换可能擦掉原本挡住 URL 规则的 `>`），因此迭代到结果不再变化为止。
pub(crate) fn redact_text(text: &str) -> String {
    let mut current = redact_once(text);
    for _ in 0..MAX_PASSES {
        let next = redact_once(&current);
        if next == current {
            break;
        }
        current = next;
    }
    current
}

fn redact_once(text: &str) -> String {
    let text = redact_url_userinfo(text);
    let text = redact_key_values(&text);
    let text = redact_bearer(&text);
    redact_prefixed_tokens(&text)
}

fn is_ident_byte(b: u8) -> bool {
    b.is_ascii_alphanumeric() || b == b'_' || b == b'-'
}

/// `Bearer` 令牌的结束字节：空白、URL 参数分隔符、引号与成对括号（令牌字母表不含这些字符）。
fn is_token_end(b: u8) -> bool {
    b.is_ascii_whitespace()
        || matches!(
            b,
            b'&' | b','
                | b';'
                | b'"'
                | b'\''
                | b'`'
                | b'\\'
                | b'<'
                | b'>'
                | b'('
                | b')'
                | b'['
                | b']'
                | b'{'
                | b'}'
        )
}

fn skip_spaces(bytes: &[u8], mut i: usize) -> usize {
    while i < bytes.len() && (bytes[i] == b' ' || bytes[i] == b'\t') {
        i += 1;
    }
    i
}

fn scan_token_end(bytes: &[u8], mut i: usize) -> usize {
    while i < bytes.len() && !is_token_end(bytes[i]) {
        i += 1;
    }
    i
}

/// 把 `[start, end)` 替换成 `replacement` 写入 `out`；空值或已脱敏的值跳过，返回是否发生替换。
fn push_redacted(
    out: &mut String,
    text: &str,
    last: &mut usize,
    start: usize,
    end: usize,
    replacement: &str,
) -> bool {
    if end <= start || &text[start..end] == REDACTED || &text[start..end] == replacement {
        return false;
    }
    out.push_str(&text[*last..start]);
    out.push_str(replacement);
    *last = end;
    true
}

/// `scheme://user:pass@host` → `scheme://[REDACTED]@host`。
fn redact_url_userinfo(text: &str) -> String {
    let bytes = text.as_bytes();
    let mut out = String::with_capacity(text.len());
    let mut last = 0;
    let mut i = 0;
    while i + 3 <= bytes.len() {
        if &bytes[i..i + 3] != b"://" {
            i += 1;
            continue;
        }
        let authority_start = i + 3;
        let mut end = authority_start;
        while end < bytes.len()
            && !bytes[end].is_ascii_whitespace()
            && !matches!(
                bytes[end],
                b'/' | b'?' | b'#' | b'"' | b'\'' | b'`' | b'<' | b'>' | b'\\'
            )
        {
            end += 1;
        }
        if let Some(at) = bytes[authority_start..end].iter().rposition(|b| *b == b'@') {
            push_redacted(
                &mut out,
                text,
                &mut last,
                authority_start,
                authority_start + at,
                REDACTED,
            );
        }
        // 从 authority 内继续找下一个 `://`（`a://x@b://y@c` 这类拼接串），但不回退到已输出位置之前。
        i = authority_start.max(last);
    }
    out.push_str(&text[last..]);
    out
}

/// `api_key=...`、`password: ...`、`"secret": "..."`、`\"token\":\"...\"`、`--password ...`、
/// `Authorization: Bearer ...` 等键值对。
fn redact_key_values(text: &str) -> String {
    let bytes = text.as_bytes();
    let mut out = String::with_capacity(text.len());
    let mut last = 0;
    let mut i = 0;
    // 括号配对扫描的总字节预算：攻击者可控文本里成串的 `token=(` 若每处都扫到末尾是平方复杂度。
    let mut bracket_budget = text
        .len()
        .saturating_mul(4)
        .saturating_add(BRACKET_SCAN_SLACK);
    while i < bytes.len() {
        if !is_ident_byte(bytes[i]) {
            i += 1;
            continue;
        }
        let key_start = i;
        while i < bytes.len() && is_ident_byte(bytes[i]) {
            i += 1;
        }
        let key = &text[key_start..i];
        if !is_sensitive_key(key) {
            continue;
        }
        let Some((value_start, key_delim)) = assignment(bytes, key, i) else {
            continue;
        };
        let Some((start, end, replacement)) =
            value_span(text, key, value_start, key_delim, &mut bracket_budget)
        else {
            continue;
        };
        push_redacted(&mut out, text, &mut last, start, end, &replacement);
        i = end.max(i);
    }
    out.push_str(&text[last..]);
    out
}

/// 引号定界符：`"`、`'` 或反引号，前面可带 `2^n - 1` 个反斜杠，对应被逐层 JSON 转义的引号
/// （`"`、`\"`、`\\\"`…）。
#[derive(Debug, Clone, Copy)]
struct Delim {
    quote: u8,
    slashes: usize,
}

impl Delim {
    fn len(self) -> usize {
        self.slashes + 1
    }

    fn text(self) -> String {
        let mut s = "\\".repeat(self.slashes);
        s.push(char::from(self.quote));
        s
    }
}

fn delimiter_at(bytes: &[u8], start: usize) -> Option<Delim> {
    let mut k = start;
    while bytes.get(k) == Some(&b'\\') {
        k += 1;
    }
    let quote = *bytes.get(k)?;
    let slashes = k - start;
    (matches!(quote, b'"' | b'\'' | b'`') && (slashes + 1).is_power_of_two())
        .then_some(Delim { quote, slashes })
}

/// 找与 `delim` 同层的闭合定界符起点；找不到时擦到文本末尾。
///
/// 同层闭合引号前的反斜杠数 `n` 满足 `n % (2·(d+1)) == d`（`d` 为开引号的反斜杠数），
/// 其余“反斜杠 + 引号”组合是值内被转义的引号，例如普通引号值里的 `\"`、一次转义值里的 `\\\"`。
fn find_closing(bytes: &[u8], mut j: usize, delim: Delim) -> usize {
    let period = 2 * (delim.slashes + 1);
    while j < bytes.len() {
        let run_start = j;
        while j < bytes.len() && bytes[j] == b'\\' {
            j += 1;
        }
        if j >= bytes.len() {
            break;
        }
        if bytes[j] == delim.quote && (j - run_start) % period == delim.slashes {
            return j - delim.slashes;
        }
        j += 1;
    }
    bytes.len()
}

/// 敏感键名之后的赋值形式：返回值起点与键名的闭合引号（有则为 JSON 语境）。
fn assignment(bytes: &[u8], key: &str, key_end: usize) -> Option<(usize, Option<Delim>)> {
    let mut j = key_end;
    let key_delim = delimiter_at(bytes, j).filter(|d| d.quote != b'`');
    if let Some(d) = key_delim {
        j += d.len();
    }
    let after_quote = j;
    j = skip_spaces(bytes, j);
    match bytes.get(j) {
        Some(b':' | b'=') => {
            j += 1;
            // Ruby / Perl 风格 `api_key => 'x'`。
            if bytes.get(j) == Some(&b'>') {
                j += 1;
            }
            Some((skip_spaces(bytes, j), key_delim))
        }
        // 空白分隔的命令行选项 `--password hunter2`；下一个参数仍是选项时不视为值。
        Some(&next)
            if key.starts_with("--") && after_quote == key_end && j > key_end && next != b'-' =>
        {
            Some((j, None))
        }
        _ => None,
    }
}

/// 括号配对扫描预算中与文本长度无关的固定部分，保证短文本里的长括号值也能完整配对。
const BRACKET_SCAN_SLACK: usize = 64 * 1024;

/// 值以 `{` `[` `(` `<` 开头时返回配对闭合符之后的位置；未配对或预算耗尽时返回 `None`。
///
/// JSON 语境下传入键名的定界符 `strings`：同层字符串整体跳过，`"a}b"` 里的括号不参与计数。
/// 每扫描一个字节消耗一点 `budget`，使一次 `redact_key_values` 的配对总工作量与文本长度成线性。
fn bracket_end(
    bytes: &[u8],
    start: usize,
    strings: Option<Delim>,
    budget: &mut usize,
) -> Option<usize> {
    let (open, close) = match bytes.get(start)? {
        b'{' => (b'{', b'}'),
        b'[' => (b'[', b']'),
        b'(' => (b'(', b')'),
        b'<' => (b'<', b'>'),
        _ => return None,
    };
    let mut depth = 0_usize;
    let mut k = start;
    while k < bytes.len() {
        if *budget == 0 {
            return None;
        }
        if let Some(d) = strings {
            let run_start = k;
            while k < bytes.len() && bytes[k] == b'\\' {
                k += 1;
            }
            if k >= bytes.len() {
                return None;
            }
            if bytes[k] == d.quote && k - run_start == d.slashes {
                let closing = find_closing(bytes, k + 1, d);
                *budget = budget.saturating_sub(closing.saturating_sub(run_start));
                k = closing.saturating_add(d.len());
                continue;
            }
        }
        *budget -= 1;
        let b = bytes[k];
        if b == open {
            depth += 1;
        } else if b == close {
            depth -= 1;
            if depth == 0 {
                return Some(k + 1);
            }
        }
        k += 1;
    }
    None
}

/// 无引号值在非 JSON 语境下的结束位置：只在空白、引号与 `&` 处截止，宁可多擦不漏擦
/// （`DB_PASSWORD=Xk9,mP2(q)z` 整段擦除）；反斜杠后紧跟引号时视为外层转义定界符而截止。
fn loose_value_end(bytes: &[u8], mut i: usize) -> usize {
    while i < bytes.len() {
        match bytes[i] {
            b if b.is_ascii_whitespace() => break,
            b'"' | b'\'' | b'`' | b'&' => break,
            b'\\' => {
                let mut k = i;
                while bytes.get(k) == Some(&b'\\') {
                    k += 1;
                }
                if matches!(bytes.get(k), Some(b'"' | b'\'' | b'`')) {
                    break;
                }
                i = k;
            }
            _ => i += 1,
        }
    }
    i
}

/// JSON 语境的裸值（数字、布尔、`null`）结束位置。
fn json_scalar_end(bytes: &[u8], mut i: usize) -> usize {
    while i < bytes.len()
        && !bytes[i].is_ascii_whitespace()
        && !matches!(bytes[i], b',' | b'}' | b']' | b'"' | b'\'' | b'\\')
    {
        i += 1;
    }
    i
}

/// 解析待替换区间 `[start, end)` 与替换文本；值为 JSON `null` 时返回 `None`。
fn value_span(
    text: &str,
    key: &str,
    start: usize,
    key_delim: Option<Delim>,
    bracket_budget: &mut usize,
) -> Option<(usize, usize, String)> {
    let bytes = text.as_bytes();
    let is_authorization = key.to_ascii_lowercase().ends_with("authorization");
    let mut j = start;
    if let Some(d) = delimiter_at(bytes, j) {
        j += d.len();
        if is_authorization {
            j = skip_auth_scheme(text, j);
        }
        return Some((j, find_closing(bytes, j, d), REDACTED.to_owned()));
    }
    if is_authorization {
        j = skip_auth_scheme(text, j);
    }
    let paired = bracket_end(bytes, j, key_delim, bracket_budget);
    match key_delim {
        // JSON 语境（包括无法整体解析的 NDJSON）：替换成带同层引号的字符串，结果仍是合法 JSON。
        Some(d) => {
            let end = paired.unwrap_or_else(|| json_scalar_end(bytes, j));
            if &text[j..end] == "null" {
                return None;
            }
            let quoted = format!("{q}{REDACTED}{q}", q = d.text());
            Some((j, end, quoted))
        }
        None => {
            // 括号内可含空白（`<secret value>`），闭合后仍按无引号规则继续到边界（`(a)bc`）。
            let end = loose_value_end(bytes, paired.unwrap_or(j));
            Some((j, end, REDACTED.to_owned()))
        }
    }
}

/// 跳过 `Bearer `、`Basic ` 等认证方案词，返回凭据起点；无方案词时原样返回。
fn skip_auth_scheme(text: &str, start: usize) -> usize {
    let bytes = text.as_bytes();
    let mut end = start;
    while end < bytes.len() && bytes[end].is_ascii_alphabetic() {
        end += 1;
    }
    let word = &text[start..end];
    let followed_by_space = matches!(bytes.get(end), Some(b' ' | b'\t'));
    if followed_by_space && AUTH_SCHEMES.iter().any(|s| word.eq_ignore_ascii_case(s)) {
        skip_spaces(bytes, end)
    } else {
        start
    }
}

/// `Bearer <token>` → `Bearer [REDACTED]`（大小写不敏感）。
fn redact_bearer(text: &str) -> String {
    const WORD: &[u8] = b"bearer";
    let bytes = text.as_bytes();
    let mut out = String::with_capacity(text.len());
    let mut last = 0;
    let mut i = 0;
    while i + WORD.len() <= bytes.len() {
        let at_boundary = i == 0 || !bytes[i - 1].is_ascii_alphanumeric();
        if !at_boundary || !bytes[i..i + WORD.len()].eq_ignore_ascii_case(WORD) {
            i += 1;
            continue;
        }
        let after = i + WORD.len();
        if !matches!(bytes.get(after), Some(b' ' | b'\t')) {
            i = after;
            continue;
        }
        let token_start = skip_spaces(bytes, after);
        let token_end = scan_token_end(bytes, token_start);
        push_redacted(&mut out, text, &mut last, token_start, token_end, REDACTED);
        i = token_end.max(after);
    }
    out.push_str(&text[last..]);
    out
}

/// `sk-...`、`ghp_...`、`AIza...`、`AKIA...` 等带厂商前缀的令牌整体替换。
fn redact_prefixed_tokens(text: &str) -> String {
    let bytes = text.as_bytes();
    let mut out = String::with_capacity(text.len());
    let mut last = 0;
    let mut i = 0;
    while i < bytes.len() {
        if i > 0 && bytes[i - 1].is_ascii_alphanumeric() {
            i += 1;
            continue;
        }
        let matched = TOKEN_PREFIXES.iter().find_map(|prefix| {
            let prefix = prefix.as_bytes();
            if !bytes[i..].starts_with(prefix) {
                return None;
            }
            let body_start = i + prefix.len();
            let mut end = body_start;
            while end < bytes.len() && is_ident_byte(bytes[end]) {
                end += 1;
            }
            (end - body_start >= MIN_TOKEN_BODY).then_some(end)
        });
        match matched {
            Some(end) => {
                push_redacted(&mut out, text, &mut last, i, end, REDACTED);
                i = end;
            }
            None => i += 1,
        }
    }
    out.push_str(&text[last..]);
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn sensitive_keys_match_adr_list_case_and_separator_insensitively() {
        for key in [
            "api_key",
            "apikey",
            "x-api-key",
            "X-Api-Key",
            "Authorization",
            "auth_token",
            "access-token",
            "refresh_token",
            "id_token",
            "secret",
            "client_secret",
            "PASSWORD",
            "passwd",
            "private_key",
            "credential",
            "session_token",
            "bearer_token",
            "db_password",
            "GITHUB_TOKEN",
            "aws_secret_access_key",
            "Proxy-Authorization",
        ] {
            assert!(is_sensitive_key(key), "{key} 应视为敏感键");
        }
        for key in [
            "path",
            "command",
            "max_tokens",
            "input_tokens",
            "token_budget",
            "tokenizer",
            "author",
            "keyword",
            "secretary_name",
        ] {
            assert!(!is_sensitive_key(key), "{key} 不应视为敏感键");
        }
    }

    #[test]
    fn json_keys_are_replaced_recursively_but_null_is_kept() {
        let mut value = json!({
            "api_key": "k1",
            "nested": { "Password": 1234, "list": [{ "client-secret": { "a": "b" } }] },
            "refresh_token": null,
            "path": "/tmp/a",
            "count": 3,
        });
        redact_value(&mut value);
        assert_eq!(
            value,
            json!({
                "api_key": "[REDACTED]",
                "nested": { "Password": "[REDACTED]", "list": [{ "client-secret": "[REDACTED]" }] },
                "refresh_token": null,
                "path": "/tmp/a",
                "count": 3,
            })
        );
    }

    #[test]
    fn inline_vendor_tokens_are_scrubbed_with_word_boundaries() {
        assert_eq!(
            redact_text("key sk-ant-api03-abcdefgh123 and sk-proj-ABCDEFGH99"),
            "key [REDACTED] and [REDACTED]"
        );
        assert_eq!(
            redact_text("GH=ghp_aaaaBBBB1111 G=AIzaSyD-xxxx1234 A=AKIAIOSFODNN7EXAMPLE"),
            "GH=[REDACTED] G=[REDACTED] A=[REDACTED]"
        );
        assert_eq!(redact_text("github_pat_11ABCDEFG0123"), "[REDACTED]");
        // 前缀出现在单词内部或令牌过短时不擦除。
        assert_eq!(
            redact_text("risk-assessment task-runner"),
            "risk-assessment task-runner"
        );
        assert_eq!(redact_text("use sk-learn now"), "use sk-learn now");
    }

    #[test]
    fn bearer_and_authorization_headers_keep_scheme_word() {
        assert_eq!(
            redact_text("curl -H 'Authorization: Bearer eyJhbGc.iOi-J9' x"),
            "curl -H 'Authorization: Bearer [REDACTED]' x"
        );
        assert_eq!(
            redact_text("authorization=Basic dXNlcjpwYXNz"),
            "authorization=Basic [REDACTED]"
        );
        assert_eq!(redact_text("bearer   abc.def"), "bearer   [REDACTED]");
        assert_eq!(redact_text("x-api-key: k-123456"), "x-api-key: [REDACTED]");
        assert_eq!(redact_text("X-API-KEY=abc"), "X-API-KEY=[REDACTED]");
        // `bearer_token` 后无空白不是 Bearer 头，但作为键值对仍被擦除。
        assert_eq!(redact_text("bearer_token=zzz"), "bearer_token=[REDACTED]");
    }

    #[test]
    fn query_params_quoted_values_and_url_userinfo_are_scrubbed() {
        assert_eq!(
            redact_text("https://user:pass@host.example/p?token=abc&api_key=def&page=2#top"),
            "https://[REDACTED]@host.example/p?token=[REDACTED]&api_key=[REDACTED]&page=2#top"
        );
        assert_eq!(
            redact_text(r#"{"password": "p@ss w0rd", "user": "zach"}"#),
            r#"{"password": "[REDACTED]", "user": "zach"}"#
        );
        assert_eq!(
            redact_text("secret='a b c' rest"),
            "secret='[REDACTED]' rest"
        );
        assert_eq!(
            redact_text("git@github.com:org/repo"),
            "git@github.com:org/repo"
        );
        assert_eq!(redact_text("https://host/@me"), "https://host/@me");
    }

    #[test]
    fn redaction_is_idempotent_and_preserves_non_ascii() {
        let once =
            redact_text("密码 password=秘密值 令牌 Bearer 中文令牌 https://张三:口令@主机/路径");
        assert_eq!(
            once,
            "密码 password=[REDACTED] 令牌 Bearer [REDACTED] https://[REDACTED]@主机/路径"
        );
        assert_eq!(redact_text(&once), once);
        assert_eq!(redact_text(""), "");
        assert_eq!(redact_text("password="), "password=");
    }

    #[test]
    fn escaped_json_inside_plain_text_is_scrubbed() {
        assert_eq!(
            redact_text(r#"POST body={\"password\":\"hunter2\",\"user\":\"z\"} ok"#),
            r#"POST body={\"password\":\"[REDACTED]\",\"user\":\"z\"} ok"#
        );
        assert_eq!(
            redact_text(r#"log: {\"api_key\": \"k-1 2\"}"#),
            r#"log: {\"api_key\": \"[REDACTED]\"}"#
        );
    }

    #[test]
    fn space_separated_cli_flags_and_arrow_assignments_are_scrubbed() {
        assert_eq!(
            redact_text("mysql --password hunter2 -h db"),
            "mysql --password [REDACTED] -h db"
        );
        assert_eq!(
            redact_text("tool --api-key 'abc 123' --token\tt0k --verbose"),
            "tool --api-key '[REDACTED]' --token\t[REDACTED] --verbose"
        );
        // 下一个参数仍是选项时不吞掉它；非敏感选项不受影响。
        assert_eq!(redact_text("cmd --no-password -v"), "cmd --no-password -v");
        assert_eq!(redact_text("run --token-budget 5"), "run --token-budget 5");
        assert_eq!(
            redact_text("{ api_key => 'x1', :secret => \"y2\" }"),
            "{ api_key => '[REDACTED]', :secret => \"[REDACTED]\" }"
        );
    }

    #[test]
    fn name_value_header_pairs_are_scrubbed() {
        let mut value = json!({
            "headers": [
                { "name": "Authorization", "value": "abc123" },
                { "key": "X-Api-Key", "value": { "v": "k" } },
                { "name": "Accept", "value": "text/html" },
                { "name": "Cookie", "value": null },
            ]
        });
        redact_value(&mut value);
        assert_eq!(
            value,
            json!({
                "headers": [
                    { "name": "Authorization", "value": "[REDACTED]" },
                    { "key": "X-Api-Key", "value": "[REDACTED]" },
                    { "name": "Accept", "value": "text/html" },
                    { "name": "Cookie", "value": null },
                ]
            })
        );
    }

    #[test]
    fn unquoted_values_are_scrubbed_whole_including_punctuation() {
        assert_eq!(
            redact_text("默认账号 admin，password: `hunter2`"),
            "默认账号 admin，password: `[REDACTED]`"
        );
        assert_eq!(
            redact_text("DB_PASSWORD=Xk9,mP2(q)z\nHOST=db"),
            "DB_PASSWORD=[REDACTED]\nHOST=db"
        );
        assert_eq!(
            redact_text(r"api_key=abc\def end"),
            "api_key=[REDACTED] end"
        );
        assert_eq!(
            redact_text("password=<secret value> next"),
            "password=[REDACTED] next"
        );
        assert_eq!(redact_text("secret=(a)bc;d x"), "secret=[REDACTED] x");
        // 外层是转义 JSON 时，裸值在 `\"` 前截止，不吞掉外层定界符。
        assert_eq!(
            redact_text(r#"{\"cmd\":\"export API_KEY=abc\"}"#),
            r#"{\"cmd\":\"export API_KEY=[REDACTED]\"}"#
        );
    }

    #[test]
    fn quoted_values_honor_backslash_escapes_at_every_depth() {
        assert_eq!(
            redact_text(r#"{"password": "ab\"cd", "u": 1}"#),
            r#"{"password": "[REDACTED]", "u": 1}"#
        );
        assert_eq!(
            redact_text(r#"{"password": "ab\\", "u": 1}"#),
            r#"{"password": "[REDACTED]", "u": 1}"#
        );
        assert_eq!(
            redact_text(r#"log {\"password\":\"ab\\\"cd\",\"u\":1}"#),
            r#"log {\"password\":\"[REDACTED]\",\"u\":1}"#
        );
        // 三层嵌套：`password` 后紧跟 `\\\"`。
        let nested = r#"log: {"req":"{\"body\":\"{\\\"password\\\":\\\"hunter2\\\"}\"}"}"#;
        let redacted = redact_text(nested);
        assert!(!redacted.contains("hunter2"), "{redacted}");
        assert_eq!(
            redacted,
            r#"log: {"req":"{\"body\":\"{\\\"password\\\":\\\"[REDACTED]\\\"}\"}"}"#
        );
    }

    #[test]
    fn bare_json_values_stay_valid_json_and_null_is_kept() {
        let ndjson = "{\"password\": 123456}\n{\"refresh_token\": null}\n{\"secret\": {\"a\": 1}}";
        let redacted = redact_tool_text(ndjson);
        assert_eq!(
            redacted,
            "{\"password\": \"[REDACTED]\"}\n{\"refresh_token\": null}\n{\"secret\": \"[REDACTED]\"}"
        );
        for line in redacted.lines() {
            serde_json::from_str::<Value>(line).expect("逐行仍是合法 JSON");
        }
        assert_eq!(
            redact_text(r#"{\"token\":true}"#),
            r#"{\"token\":\"[REDACTED]\"}"#
        );
    }

    #[test]
    fn json_text_without_hits_is_returned_verbatim() {
        for text in [
            r#"{"z":1,"a":2}"#,
            r#"{"id": 12345678901234567890123, "nested": {"b": [1, 2]}}"#,
            "[1,  2,\n 3]",
        ] {
            assert_eq!(redact_tool_text(text), text);
        }
    }

    #[test]
    fn duplicate_keys_never_leak_the_dropped_earlier_value() {
        // serde_json 解析重复键只保留最后一个；原样返回原文会把前值里的明文带进数据库。
        let text = r#"{"api_key": "sk-ant-api03-abcdefghijk", "api_key": null}"#;
        let redacted = redact_tool_text(text);
        assert!(!redacted.contains("sk-ant-api03-abcdefghijk"), "{redacted}");
        serde_json::from_str::<Value>(&redacted).expect("仍是合法 JSON");
        let redacted = redact_tool_text(r#"{"note": "password=hunter2", "note": "ok"}"#);
        assert!(!redacted.contains("hunter2"), "{redacted}");
        let redacted = redact_tool_text(r#"[{"a": {"x": "ghp_aaaaBBBB1111", "x": 1}}]"#);
        assert!(!redacted.contains("ghp_aaaaBBBB1111"), "{redacted}");

        let mut rng = Lcg(7);
        let keys = ["api_key", "note", "cmd", "x", "Authorization"];
        let secrets = [
            "password=Q-dup-1",
            "Bearer Q-dup-2",
            "sk-ant-api03-Qdup00003",
            "https://u:Q-dup-4@h/r",
        ];
        for _ in 0..500 {
            let key = rng.pick(&keys);
            let secret = rng.pick(&secrets);
            let later = rng.pick(&["null", "\"ok\"", "1"]);
            let text = format!(r#"{{"{key}": "{secret}", "{key}": {later}}}"#);
            let redacted = redact_tool_text(&text);
            assert!(
                !redacted.contains("Q-dup") && !redacted.contains("Qdup"),
                "{text} -> {redacted}"
            );
        }
    }

    #[test]
    fn json_context_brackets_skip_string_contents() {
        let ndjson = "{\"secret\": {\"note\": \"a}b\", \"value\": \"hunter2\"}}\n{\"ok\":1}";
        let redacted = redact_tool_text(ndjson);
        assert_eq!(redacted, "{\"secret\": \"[REDACTED]\"}\n{\"ok\":1}");
        for line in redacted.lines() {
            serde_json::from_str::<Value>(line).expect("逐行仍是合法 JSON");
        }
        assert_eq!(
            redact_text(r#"log {\"secret\": {\"n\": \"a]b}\", \"v\": \"hunter2\"}} end"#),
            r#"log {\"secret\": \"[REDACTED]\"} end"#
        );
    }

    #[test]
    fn unmatched_open_brackets_are_scanned_in_linear_time() {
        // 每个“敏感键 + 未配对开括号”若都扫到文本末尾，256 KiB 输入要做数十亿次比较。
        let text = "token=( ".repeat(32 * 1024);
        let started = std::time::Instant::now();
        let redacted = redact_text(&text);
        let elapsed = started.elapsed();
        assert_eq!(redacted, "token=[REDACTED] ".repeat(32 * 1024));
        assert!(
            elapsed < std::time::Duration::from_secs(2),
            "耗时 {elapsed:?}"
        );
    }

    #[test]
    fn redacted_object_keys_that_collide_keep_every_entry() {
        let mut value = json!({
            "https://a:x@h/r": "ok",
            "https://b:y@h/r": "fail",
            "sk-ant-api03-aaaaaaaaaa": 1,
            "sk-ant-api03-bbbbbbbbbb": 2,
        });
        assert!(redact_value(&mut value));
        assert_eq!(
            value,
            json!({
                "https://[REDACTED]@h/r": "ok",
                "https://[REDACTED]@h/r#2": "fail",
                "[REDACTED]": 1,
                "[REDACTED]#2": 2,
            })
        );
        assert!(!redact_value(&mut value), "二次脱敏无变化");
    }

    #[test]
    fn argv_arrays_and_object_keys_are_scrubbed() {
        let mut value = json!({
            "program": "mysql",
            "args": ["-u", "root", "--password", "hunter2", "--api-key", "-x", "--db", "prod"],
            "results": {
                "https://ci:s3cr3t@git.example.com/repo.git": "ok",
                "sk-ant-api03-abcdefghijk": { "usage": 3 },
            },
        });
        assert!(redact_value(&mut value));
        assert_eq!(
            value,
            json!({
                "program": "mysql",
                "args": ["-u", "root", "--password", "[REDACTED]", "--api-key", "-x", "--db", "prod"],
                "results": {
                    "https://[REDACTED]@git.example.com/repo.git": "ok",
                    "[REDACTED]": { "usage": 3 },
                },
            })
        );
        assert!(!redact_value(&mut value), "二次脱敏无变化");
    }

    /// 线性同余伪随机数：测试可复现，且不为一个测试引入 proptest 依赖。
    struct Lcg(u64);

    impl Lcg {
        fn next(&mut self) -> usize {
            self.0 = self
                .0
                .wrapping_mul(6_364_136_223_846_793_005)
                .wrapping_add(1_442_695_040_888_963_407);
            usize::try_from(self.0 >> 33).unwrap_or(0)
        }

        fn pick<'a>(&mut self, items: &[&'a str]) -> &'a str {
            items[self.next() % items.len()]
        }
    }

    #[test]
    fn arbitrary_secrets_in_assignment_templates_never_survive() {
        // 不含空白、引号与 `&`：这些字符在无引号语境下本就是值边界。
        const CHARS: [&str; 34] = [
            "a", "Z", "9", "!", "#", "$", "%", "(", ")", "*", "+", ",", "-", ".", "/", ":", ";",
            "<", "=", ">", "?", "@", "[", "]", "^", "_", "{", "|", "}", "~", "\\", "中", "é", "𠀀",
        ];
        const TEMPLATES: [&str; 9] = [
            "password={S}",
            "x DB_PASSWORD: {S} tail",
            "run --api-key {S} --v",
            "x-api-key:{S}",
            "{\"password\": \"{S}\", \"u\": 1}",
            "secret='{S}' end",
            "token: `{S}`",
            "{\\\"password\\\":\\\"{S}\\\"}",
            "authorization=Bearer {S}",
        ];
        let mut rng = Lcg(0x5eed);
        for _ in 0..4_000 {
            let len = 4 + rng.next() % 12;
            let secret: String = std::iter::once("Q")
                .chain((0..len).map(|_| rng.pick(&CHARS)))
                .collect();
            let template = rng.pick(&TEMPLATES);
            let text = template.replace("{S}", &secret);
            let once = redact_text(&text);
            assert!(!once.contains(&secret), "{text:?} -> {once:?}");
            assert_eq!(redact_text(&once), once, "幂等：{text:?}");
        }
    }

    #[test]
    fn arbitrary_inputs_never_panic_and_are_idempotent() {
        const PIECES: [&str; 30] = [
            "password",
            "api_key",
            "--token",
            "Authorization",
            "Bearer ",
            "sk-ant-",
            "ghp_",
            "AKIA",
            "://",
            "@",
            "=",
            ":",
            "=>",
            " ",
            "\t",
            "\n",
            "\"",
            "'",
            "`",
            "\\",
            "\\\"",
            "{",
            "}",
            "(",
            "<",
            "&",
            "abcdEFGH1234",
            "中文",
            "é",
            "null",
        ];
        let mut rng = Lcg(42);
        for _ in 0..4_000 {
            let len = rng.next() % 24;
            let text: String = (0..len).map(|_| rng.pick(&PIECES)).collect();
            let once = redact_text(&text);
            assert_eq!(redact_text(&once), once, "幂等：{text:?}");
            let _ = redact_tool_text(&text);
        }
    }

    #[test]
    fn json_text_output_stays_parseable_after_redaction() {
        let text = r#"{"cmd":"curl -H \"Authorization: Bearer abc123\"","token":"t"}"#;
        let redacted = redact_tool_text(text);
        let parsed: Value = serde_json::from_str(&redacted).expect("仍是合法 JSON");
        assert_eq!(parsed["token"], "[REDACTED]");
        assert_eq!(
            parsed["cmd"],
            "curl -H \"Authorization: Bearer [REDACTED]\""
        );
        // 非 JSON 文本走纯内联规则。
        assert_eq!(
            redact_tool_text("{not json password=x"),
            "{not json password=[REDACTED]"
        );
    }

    #[test]
    fn base64_images_are_untouched_and_url_images_are_scrubbed() {
        let record = TraceToolRecord {
            tool_use_id: "tu".to_owned(),
            tool_name: "shot".to_owned(),
            arguments: json!({ "note": "AKIAIOSFODNN7EXAMPLE" }),
            output: ToolOutput {
                content: vec![
                    ToolResultContent::Image(ImageSource::Base64 {
                        media_type: "image/png".to_owned(),
                        data: "AKIAIOSFODNN7EXAMPLE+sk-abcdefghijk==".to_owned(),
                    }),
                    ToolResultContent::Image(ImageSource::Url {
                        url: "https://u:p@h/x.png?sig=1&token=abc".to_owned(),
                    }),
                ],
                is_error: true,
            },
            duration_ms: 9,
        };
        let redacted = redact_tool_record(&record);
        assert_eq!(redacted.arguments, json!({ "note": "[REDACTED]" }));
        assert_eq!(redacted.output.content[0], record.output.content[0]);
        assert_eq!(
            redacted.output.content[1],
            ToolResultContent::Image(ImageSource::Url {
                url: "https://[REDACTED]@h/x.png?sig=1&token=[REDACTED]".to_owned()
            })
        );
        assert!(redacted.output.is_error);
        assert_eq!(redacted.duration_ms, 9);
        assert_eq!(redacted.tool_use_id, "tu");
    }
}
