//! PEM 私钥块（裸块、缩进/行号/diff 前缀与同行转义 PEM）扫描与有界抑制规则（ADR-0015 第 5 节）。

use super::REDACTED;

/// PEM 私钥块抑制上限：BEGIN 行之后最多吞并 400 行（ADR-0015 第 5 节）。
pub const PEM_MAX_SUPPRESS_LINES: usize = 400;

/// PEM 私钥块抑制上限：BEGIN 行之后最多吞并 32 KiB（ADR-0015 第 5 节）。
pub const PEM_MAX_SUPPRESS_BYTES: usize = 32 * 1024;

pub(super) const PEM_BEGIN_MARKER: &str = "-----BEGIN ";
const PEM_END_MARKER: &str = "-----END ";
const PEM_PRIVATE_KEY_TAG: &str = "PRIVATE KEY";

pub(super) fn scan_unquoted_pem_end(bytes: &[u8], start: usize) -> usize {
    // 非 PRIVATE KEY 的键值后 PEM 同样受 400 行 / 32 KiB 上限约束，不预读上限之外的 END。
    let mut i = start;
    // 先走完 BEGIN 所在行。
    while i < bytes.len() && bytes[i] != b'\n' && bytes[i] != b'\r' {
        if bytes[i..].starts_with(PEM_END_MARKER.as_bytes()) {
            return scan_pem_end_line_suffix(bytes, i);
        }
        i += 1;
    }
    let mut lines_after_begin = 0usize;
    let mut bytes_after_begin = 0usize;
    while i < bytes.len() {
        let line_start = skip_single_line_ending(bytes, i);
        if line_start == bytes.len() {
            return bytes.len();
        }
        let mut line_end = line_start;
        while line_end < bytes.len() && bytes[line_end] != b'\n' && bytes[line_end] != b'\r' {
            line_end += 1;
        }
        let next_pos = skip_single_line_ending(bytes, line_end);
        let line = &bytes[line_start..line_end];
        if let Some(rel) = find_subslice(line, PEM_END_MARKER.as_bytes()) {
            return scan_pem_end_line_suffix(bytes, line_start + rel);
        }
        lines_after_begin += 1;
        bytes_after_begin += next_pos - line_start;
        if lines_after_begin >= PEM_MAX_SUPPRESS_LINES
            || bytes_after_begin >= PEM_MAX_SUPPRESS_BYTES
        {
            return line_end;
        }
        i = line_end;
    }
    bytes.len()
}

fn scan_pem_end_line_suffix(bytes: &[u8], end_marker_pos: usize) -> usize {
    let mut i = end_marker_pos + PEM_END_MARKER.len();
    while i < bytes.len() && bytes[i] != b'\n' && bytes[i] != b'\r' {
        i += 1;
        if bytes[end_marker_pos..i].ends_with(b"-----") {
            return i;
        }
    }
    i
}

fn skip_single_line_ending(bytes: &[u8], pos: usize) -> usize {
    if pos >= bytes.len() {
        return pos;
    }
    if bytes[pos] == b'\r' {
        if bytes.get(pos + 1) == Some(&b'\n') {
            pos + 2
        } else {
            pos + 1
        }
    } else if bytes[pos] == b'\n' {
        pos + 1
    } else {
        pos
    }
}

/// 判断单行中是否存在 PEM 私钥块起始标记（`-----BEGIN ` 且头含 `PRIVATE KEY`），返回其字节偏移。
fn pem_private_key_begin_offset(line: &str) -> Option<usize> {
    let mut cursor = 0;
    while let Some(rel) = line[cursor..].find(PEM_BEGIN_MARKER) {
        let pos = cursor + rel;
        let after_begin = &line[pos + PEM_BEGIN_MARKER.len()..];
        let header_end = after_begin.find("-----").unwrap_or(after_begin.len());
        if after_begin[..header_end].contains(PEM_PRIVATE_KEY_TAG) {
            return Some(pos);
        }
        cursor = pos + PEM_BEGIN_MARKER.len();
    }
    None
}

/// 查找单行中首个 PEM 结束标记 `-----END ...-----` 结束后的字节偏移。
#[must_use]
pub fn pem_end_marker_end_offset(line: &str) -> Option<usize> {
    let end_rel = line.find(PEM_END_MARKER)?;
    Some(scan_pem_end_line_suffix(line.as_bytes(), end_rel))
}

/// 按行切分文本并保留每行精确行尾（`\r\n`、`\n`、`\r` 或末行空串）。
fn split_lines_preserving_endings(input: &str) -> Vec<(&str, &str)> {
    let bytes = input.as_bytes();
    let mut lines = Vec::new();
    let mut start = 0;
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'\r' {
            let end_len = if bytes.get(i + 1) == Some(&b'\n') {
                2
            } else {
                1
            };
            lines.push((&input[start..i], &input[i..i + end_len]));
            i += end_len;
            start = i;
        } else if bytes[i] == b'\n' {
            lines.push((&input[start..i], &input[i..=i]));
            i += 1;
            start = i;
        } else {
            i += 1;
        }
    }
    if start < bytes.len() {
        lines.push((&input[start..], ""));
    }
    lines
}

/// 扫描单行中全部完整的内联 PEM 私钥片段并替换为 `[REDACTED]`；
/// 若行尾还开启了无同行 END 的跨行 PEM 私钥块，返回 `(前缀替换结果, Some(未闭合 BEGIN 字节偏移))`。
#[must_use]
pub fn scan_pem_line_inline(content: &str) -> (String, Option<usize>) {
    let mut out = String::with_capacity(content.len());
    let mut cursor = 0;
    while let Some(begin_rel) = pem_private_key_begin_offset(&content[cursor..]) {
        let begin_pos = cursor + begin_rel;
        if let Some(end_rel) = pem_end_marker_end_offset(&content[begin_pos..]) {
            out.push_str(&content[cursor..begin_pos]);
            out.push_str(REDACTED);
            cursor = begin_pos + end_rel;
        } else {
            out.push_str(&content[cursor..begin_pos]);
            return (out, Some(begin_pos));
        }
    }
    out.push_str(&content[cursor..]);
    (out, None)
}

/// 裸 PEM 私钥块与带前缀/缩进/diff 前缀的 PEM 私钥块整块脱敏（ADR-0015 第 5 节）。
///
/// 块边界与流式实时抑制态完全一致：
/// 结束于“含 `-----END ` 的行”与“BEGIN 之后满 400 行或累计 32 KiB”中先到者，不预读上限之外的 END。
/// 若同一行先出现完整内联 PEM 再开启跨行 BEGIN，或 END 标记尾部紧跟新 BEGIN，均继续进入下一段抑制态。
pub(super) fn redact_pem_private_key_blocks(input: &str) -> String {
    let lines = split_lines_preserving_endings(input);
    let mut out = String::with_capacity(input.len());
    let mut idx = 0;

    while idx < lines.len() {
        let (content, ending) = lines[idx];
        let (prefix_redacted, unclosed_begin) = scan_pem_line_inline(content);
        if unclosed_begin.is_none() {
            out.push_str(&prefix_redacted);
            out.push_str(ending);
            idx += 1;
            continue;
        }

        out.push_str(&prefix_redacted);
        out.push_str(REDACTED);

        let mut j = idx + 1;
        let mut lines_after_begin = 0usize;
        let mut bytes_after_begin = 0usize;
        let mut closed_with_tail = false;

        while j < lines.len() {
            let (next_content, next_ending) = lines[j];
            if let Some(end_pos) = pem_end_marker_end_offset(next_content) {
                let (tail_redacted, next_unclosed) = scan_pem_line_inline(&next_content[end_pos..]);
                if next_unclosed.is_some() {
                    if !tail_redacted.is_empty() {
                        out.push_str(&tail_redacted);
                        out.push_str(REDACTED);
                    }
                    lines_after_begin = 0;
                    bytes_after_begin = 0;
                    j += 1;
                    continue;
                }
                out.push_str(&tail_redacted);
                out.push_str(next_ending);
                j += 1;
                closed_with_tail = true;
                break;
            }
            lines_after_begin += 1;
            bytes_after_begin += next_content.len() + next_ending.len();
            if lines_after_begin >= PEM_MAX_SUPPRESS_LINES
                || bytes_after_begin >= PEM_MAX_SUPPRESS_BYTES
            {
                out.push_str(next_ending);
                j += 1;
                closed_with_tail = true;
                break;
            }
            j += 1;
        }

        if !closed_with_tail {
            // 到达文本末尾仍未遇 END 或上限：保留末行原有的行尾形态（无换行时不强加换行）。
            let last_ending = lines[j - 1].1;
            out.push_str(last_ending);
        }
        idx = j;
    }

    out
}

fn find_subslice(haystack: &[u8], needle: &[u8]) -> Option<usize> {
    haystack.windows(needle.len()).position(|w| w == needle)
}
