//! PowerShell stderr 的 CLIXML 还原为纯文本（ADR-0022 第 3 节）。
//!
//! Windows PowerShell 5.1 在“`-EncodedCommand` 启动 + 非交互 + stderr 被重定向”时无视 `-OutputFormat Text`，
//! 把错误记录序列化为 `#< CLIXML` 开头的 XML 写进 stderr（pwsh 7 已修正为尊重显式 `-OutputFormat`）。
//! 本过滤器逐块处理 stderr 字节：普通内容原样透传，遇到行首 `#< CLIXML` 后解析其后的 `<Objs>` 文档，
//! 只把 `<S>` 文本节点解码输出，丢弃进度等其余对象，直到 `</Objs>` 恢复透传。

const MARKER: &[u8] = b"#< CLIXML";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Mode {
    /// 透传；`line_start` 表示下一个字节位于行首。
    Pass { line_start: bool },
    /// 已读到行首标记，等待并吞掉其后的换行。
    AfterMarker,
    /// 位于 CLIXML 文档内。
    Xml,
    /// 已消费 `</Objs>`，吞掉其后紧跟的单个可选 `\r\n` / `\n` 后恢复透传。
    AfterEnd { seen_cr: bool },
}

/// 流式 CLIXML 过滤器：`push` 返回可立即输出的字节，`finish` 返回剩余内容。
#[derive(Debug)]
pub(crate) struct ClixmlFilter {
    mode: Mode,
    /// 透传模式下疑似标记前缀的暂存字节，或文档模式下尚未闭合的 XML 片段。
    pending: Vec<u8>,
}

impl Default for ClixmlFilter {
    fn default() -> Self {
        Self {
            mode: Mode::Pass { line_start: true },
            pending: Vec::new(),
        }
    }
}

impl ClixmlFilter {
    pub(crate) fn push(&mut self, bytes: &[u8]) -> Vec<u8> {
        let mut out = Vec::with_capacity(bytes.len());
        for &byte in bytes {
            match self.mode {
                Mode::Pass { line_start } => self.push_pass(byte, line_start, &mut out),
                Mode::AfterMarker => match byte {
                    b'\r' => {}
                    b'\n' => self.mode = Mode::Xml,
                    _ => {
                        self.mode = Mode::Xml;
                        self.pending.push(byte);
                    }
                },
                Mode::Xml => {
                    self.pending.push(byte);
                    if byte == b'>' {
                        self.drain_xml(&mut out);
                    }
                }
                Mode::AfterEnd { seen_cr } => match byte {
                    b'\r' if !seen_cr => self.mode = Mode::AfterEnd { seen_cr: true },
                    b'\n' => self.mode = Mode::Pass { line_start: true },
                    _ => {
                        self.mode = Mode::Pass { line_start: true };
                        self.push_pass(byte, true, &mut out);
                    }
                },
            }
        }
        out
    }

    pub(crate) fn finish(&mut self) -> Vec<u8> {
        // 未闭合的标记前缀或 XML 片段原样输出，宁可多给原文也不丢信息。
        self.mode = Mode::Pass { line_start: true };
        std::mem::take(&mut self.pending)
    }

    fn push_pass(&mut self, byte: u8, line_start: bool, out: &mut Vec<u8>) {
        if line_start || !self.pending.is_empty() {
            self.pending.push(byte);
            if self.pending == MARKER {
                self.pending.clear();
                self.mode = Mode::AfterMarker;
                return;
            }
            if MARKER.starts_with(&self.pending) {
                self.mode = Mode::Pass { line_start: false };
                return;
            }
            out.append(&mut self.pending);
        } else {
            out.push(byte);
        }
        self.mode = Mode::Pass {
            line_start: byte == b'\n',
        };
    }

    /// 在文档模式下尽可能多地消费已完整的元素。
    fn drain_xml(&mut self, out: &mut Vec<u8>) {
        loop {
            let Some(open) = self.pending.iter().position(|&b| b == b'<') else {
                self.pending.clear();
                return;
            };
            self.pending.drain(..open);
            let Some(tag_end) = self.pending.iter().position(|&b| b == b'>') else {
                return;
            };
            let tag = self.pending[..=tag_end].to_vec();
            if tag.starts_with(b"</Objs") {
                self.pending.drain(..=tag_end);
                let rest = std::mem::take(&mut self.pending);
                self.mode = Mode::AfterEnd { seen_cr: false };
                out.extend(self.push(&rest));
                return;
            }
            if tag.starts_with(b"<S ") || tag.starts_with(b"<S>") {
                if tag.ends_with(b"/>") {
                    self.pending.drain(..=tag_end);
                    continue;
                }
                let Some(close) = find(&self.pending, b"</S>") else {
                    return;
                };
                let inner = String::from_utf8_lossy(&self.pending[tag_end + 1..close]);
                out.extend_from_slice(decode_clixml_text(&inner).as_bytes());
                self.pending.drain(..close + b"</S>".len());
                continue;
            }
            if tag.starts_with(b"<Obj ") || tag.starts_with(b"<Obj>") {
                if tag.ends_with(b"/>") {
                    self.pending.drain(..=tag_end);
                    continue;
                }
                let Some(end) = matching_obj_end(&self.pending) else {
                    return;
                };
                self.pending.drain(..end);
                continue;
            }
            // `<Objs ...>` 与其余标签直接丢弃。
            self.pending.drain(..=tag_end);
        }
    }
}

fn find(haystack: &[u8], needle: &[u8]) -> Option<usize> {
    haystack
        .windows(needle.len())
        .position(|window| window == needle)
}

/// 返回与开头 `<Obj` 配对的 `</Obj>` 之后的偏移（支持嵌套），未闭合返回 `None`。
fn matching_obj_end(buf: &[u8]) -> Option<usize> {
    let mut depth = 0usize;
    let mut i = 0;
    while i < buf.len() {
        if buf[i..].starts_with(b"</Obj>") {
            depth = depth.checked_sub(1)?;
            i += b"</Obj>".len();
            if depth == 0 {
                return Some(i);
            }
            continue;
        }
        if buf[i..].starts_with(b"<Obj ") || buf[i..].starts_with(b"<Obj>") {
            let tag_end = buf[i..].iter().position(|&b| b == b'>')? + i;
            if buf[tag_end - 1] != b'/' {
                depth += 1;
            }
            i = tag_end + 1;
            continue;
        }
        i += 1;
    }
    None
}

/// 先还原 XML 实体，再还原 PowerShell 序列化器的 `_xHHHH_` 码元转义（如 `_x000D__x000A_`）。
fn decode_clixml_text(raw: &str) -> String {
    let unescaped = raw
        .replace("&lt;", "<")
        .replace("&gt;", ">")
        .replace("&quot;", "\"")
        .replace("&apos;", "'")
        .replace("&amp;", "&");
    let chars: Vec<char> = unescaped.chars().collect();
    let mut units: Vec<u16> = Vec::with_capacity(chars.len());
    let mut i = 0;
    while i < chars.len() {
        if chars[i] == '_'
            && chars.get(i + 1) == Some(&'x')
            && chars.get(i + 6) == Some(&'_')
            && let Ok(unit) =
                u16::from_str_radix(&chars[i + 2..i + 6].iter().collect::<String>(), 16)
        {
            units.push(unit);
            i += 7;
            continue;
        }
        let mut buf = [0u16; 2];
        units.extend_from_slice(chars[i].encode_utf16(&mut buf));
        i += 1;
    }
    String::from_utf16_lossy(&units)
}

#[cfg(test)]
mod tests {
    use super::ClixmlFilter;

    const SAMPLE: &str = "#< CLIXML\r\n<Objs Version=\"1.1.0.1\" xmlns=\"http://schemas.microsoft.com/powershell/2004/04\"><Obj S=\"progress\" RefId=\"0\"><TN RefId=\"0\"><T>System.Management.Automation.PSCustomObject</T></TN><MS><I64 N=\"SourceId\">1</I64></MS></Obj><S S=\"Error\">Get-Item : 找不到路径“C:\\x”，因为该路径不存在。_x000D__x000A_</S><S S=\"Error\">    + CategoryInfo : ObjectNotFound: (a&lt;b&amp;c) _x000D__x000A_</S></Objs>";

    fn run_in_chunks(input: &[u8], chunk: usize) -> String {
        let mut filter = ClixmlFilter::default();
        let mut out = Vec::new();
        for piece in input.chunks(chunk) {
            out.extend(filter.push(piece));
        }
        out.extend(filter.finish());
        String::from_utf8(out).expect("过滤结果应为合法 UTF-8")
    }

    #[test]
    fn clixml_error_records_are_decoded_to_plain_text_for_any_chunking() {
        let expected = "Get-Item : 找不到路径“C:\\x”，因为该路径不存在。\r\n    + CategoryInfo : ObjectNotFound: (a<b&c) \r\n";
        for chunk in [1, 2, 3, 7, 64, SAMPLE.len()] {
            assert_eq!(
                run_in_chunks(SAMPLE.as_bytes(), chunk),
                expected,
                "chunk = {chunk}"
            );
        }
    }

    #[test]
    fn plain_stderr_and_text_around_clixml_pass_through_unchanged() {
        let input = format!("native warn\n#< CLI not a marker\n{SAMPLE}\nafter-doc\n");
        let output = run_in_chunks(input.as_bytes(), 5);
        assert!(
            output.starts_with("native warn\n#< CLI not a marker\n"),
            "{output}"
        );
        assert!(output.ends_with("after-doc\n"), "{output}");
        assert!(!output.contains("CLIXML"), "{output}");
        assert!(!output.contains("<S"), "{output}");

        // 不在行首的标记不触发解析。
        let inline = "x #< CLIXML\n";
        assert_eq!(run_in_chunks(inline.as_bytes(), 3), inline);
    }

    #[test]
    fn self_closing_string_tags_do_not_swallow_following_nodes_or_stall_xml_mode() {
        let with_next = "#< CLIXML\r\n<Objs><S S=\"Error\" /><S S=\"Error\">boom</S></Objs>";
        let trailing_plain = "#< CLIXML\r\n<Objs><S S=\"Error\" /></Objs>\nplain\n";
        for chunk in [1, 2, 3, 7, 64] {
            assert_eq!(
                run_in_chunks(with_next.as_bytes(), chunk),
                "boom",
                "chunk = {chunk}"
            );
            assert_eq!(
                run_in_chunks(trailing_plain.as_bytes(), chunk),
                "plain\n",
                "chunk = {chunk}"
            );
        }
    }

    #[test]
    fn unterminated_document_keeps_pending_text_on_finish() {
        let input = "#< CLIXML\r\n<Objs><S S=\"Error\">partial";
        assert_eq!(
            run_in_chunks(input.as_bytes(), 4),
            "<S S=\"Error\">partial",
            "未闭合的文本节点在流结束时原样输出，不丢信息"
        );
    }
}
