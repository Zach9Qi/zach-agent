//! 流式转义序列安全白名单过滤、OSC 633 抽取与 Rust 侧 `CSI 6 n` 代答拦截（ADR-0026 第 3 节）。

use crate::osc633::{Osc633Event, parse_osc633};

/// 开启 OSC 8 超链接时唯一允许的 URL 协议前缀（严禁 `file://` 等本地协议）。
pub const ALLOWED_OSC8_SCHEMES: &[&str] = &["http://", "https://"];

/// 单条未闭合转义序列允许缓存的最大字节数（防恶意超长序列 OOM）。
pub const MAX_SEQUENCE_BYTES: usize = 16 * 1024;

/// 单次输入块最多触发 Rust 侧 `CSI 6 n` 代答的次数上限（防刷屏写阻塞）。
pub const MAX_DSR_REPLIES_PER_CHUNK: usize = 16;

/// 显式放行的 DEC 私有模式编号集合（ADR-0026 第 3 节）。
const ALLOWED_DEC_PRIVATE_MODES: &[&str] = &["1", "7", "25", "47", "1049", "2004"];

/// 转义过滤器配置。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct SanitizerConfig {
    /// 是否放行白名单协议（仅 `http://` / `https://`）的 OSC 8 超链接，默认 `false`。
    pub allow_osc8_hyperlinks: bool,
}

/// 过滤器从字节流产出的有序动作序列。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SanitizedAction {
    /// 已通过白名单校验的可渲染展示字节。
    Display(Vec<u8>),
    /// 从流中剥离并解析出的 OSC 633 协议事件。
    Osc633(Osc633Event),
    /// 拦截到的 `CSI 6 n` / `CSI ? 6 n` 光标位置查询（由宿主按 `vt100` 坐标有界代答）。
    DsrCursorQuery,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ParserMode {
    Ground,
    Escape,
    EscapeIntermediate,
    Csi,
    Osc { esc_seen: bool },
    IgnoreString { esc_seen: bool, len: usize },
}

/// 支持任意字节分片的流式终端输出白名单过滤器。
#[derive(Debug)]
pub struct OutputSanitizer {
    config: SanitizerConfig,
    mode: ParserMode,
    seq_buf: Vec<u8>,
    utf8_buf: Vec<u8>,
}

impl OutputSanitizer {
    #[must_use]
    pub fn new(config: SanitizerConfig) -> Self {
        Self {
            config,
            mode: ParserMode::Ground,
            seq_buf: Vec::new(),
            utf8_buf: Vec::new(),
        }
    }

    /// 输入一段原始 PTY 字节，返回过滤后的有序动作列表。
    pub fn feed(&mut self, bytes: &[u8]) -> Vec<SanitizedAction> {
        let mut actions = Vec::new();
        let mut display = Vec::new();

        for &b in bytes {
            self.step(b, &mut display, &mut actions);
        }
        flush_display(&mut display, &mut actions);
        actions
    }

    fn step(&mut self, b: u8, display: &mut Vec<u8>, actions: &mut Vec<SanitizedAction>) {
        // CAN (0x18) / SUB (0x1A) 按 ECMA-48 立即中止未完成序列并回到 Ground。
        if matches!(b, 0x18 | 0x1A) && self.mode != ParserMode::Ground {
            self.reset_to_ground();
            return;
        }

        match self.mode {
            ParserMode::Ground => self.step_ground(b, display),
            ParserMode::Escape => self.step_escape(b, display),
            ParserMode::EscapeIntermediate => self.step_escape_intermediate(b),
            ParserMode::Csi => self.step_csi(b, display, actions),
            ParserMode::Osc { esc_seen } => self.step_osc(b, esc_seen, display, actions),
            ParserMode::IgnoreString { esc_seen, len } => self.step_ignore_string(b, esc_seen, len),
        }
    }

    fn reset_to_ground(&mut self) {
        self.mode = ParserMode::Ground;
        self.seq_buf.clear();
    }

    fn step_ground(&mut self, b: u8, display: &mut Vec<u8>) {
        if b < 0x80 {
            self.utf8_buf.clear();
            if b == 0x1B {
                self.mode = ParserMode::Escape;
                self.seq_buf.clear();
            } else if matches!(b, 0x07 | 0x08 | 0x09 | 0x0A | 0x0D) || (0x20..=0x7E).contains(&b) {
                display.push(b);
            }
            return;
        }
        self.step_utf8_high_byte(b, display);
    }

    fn step_utf8_high_byte(&mut self, b: u8, display: &mut Vec<u8>) {
        if self.utf8_buf.is_empty() {
            if matches!(b, 0xC2..=0xF4) {
                self.utf8_buf.push(b);
            }
            return;
        }

        if (b & 0xC0) != 0x80 {
            // 预期续字节但收到非续字节：丢弃前残片，若是新多字节起始则重新开始。
            self.utf8_buf.clear();
            if matches!(b, 0xC2..=0xF4) {
                self.utf8_buf.push(b);
            }
            return;
        }

        self.utf8_buf.push(b);
        let expected = utf8_expected_len(self.utf8_buf[0]);
        if self.utf8_buf.len() < expected {
            return;
        }

        // 严格屏蔽 UTF-8 编码的 C1 控制字符（U+0080..=U+009F，即 0xC2 0x80..=0x9F）。
        let is_utf8_c1 = self.utf8_buf.len() == 2
            && self.utf8_buf[0] == 0xC2
            && (0x80..=0x9F).contains(&self.utf8_buf[1]);
        if !is_utf8_c1 && std::str::from_utf8(&self.utf8_buf).is_ok() {
            display.extend_from_slice(&self.utf8_buf);
        }
        self.utf8_buf.clear();
    }

    fn step_escape(&mut self, b: u8, display: &mut Vec<u8>) {
        match b {
            b'[' => {
                self.mode = ParserMode::Csi;
                self.seq_buf.clear();
            }
            b']' => {
                self.mode = ParserMode::Osc { esc_seen: false };
                self.seq_buf.clear();
            }
            b'P' | b'_' | b'^' | b'X' => {
                self.mode = ParserMode::IgnoreString {
                    esc_seen: false,
                    len: 0,
                };
                self.seq_buf.clear();
            }
            b'7' | b'8' | b'M' | b'=' | b'>' => {
                display.push(0x1B);
                display.push(b);
                self.reset_to_ground();
            }
            0x20..=0x2F => {
                self.mode = ParserMode::EscapeIntermediate;
                self.seq_buf.clear();
            }
            0x1B => {
                // 连续 ESC：保持 Escape 状态处理新序列。
                self.seq_buf.clear();
            }
            _ => {
                // 其余 ESC 单字节终结序列一律剥离。
                self.reset_to_ground();
            }
        }
    }

    fn step_escape_intermediate(&mut self, b: u8) {
        if b == 0x1B {
            self.mode = ParserMode::Escape;
            self.seq_buf.clear();
        } else if (0x20..=0x2F).contains(&b) {
            // 继续消费中间字节，限制长度防止死循环。
            if self.seq_buf.len() < 32 {
                self.seq_buf.push(b);
            } else {
                self.reset_to_ground();
            }
        } else {
            // 终结字节（或异常字节）后整条非白名单 ESC 序列丢弃。
            self.reset_to_ground();
        }
    }

    fn step_csi(&mut self, b: u8, display: &mut Vec<u8>, actions: &mut Vec<SanitizedAction>) {
        if b == 0x1B {
            self.mode = ParserMode::Escape;
            self.seq_buf.clear();
            return;
        }
        if (0x40..=0x7E).contains(&b) {
            let params_bytes = std::mem::take(&mut self.seq_buf);
            self.mode = ParserMode::Ground;
            self.dispatch_csi(&params_bytes, b, display, actions);
            return;
        }
        if (0x20..=0x3F).contains(&b) {
            if self.seq_buf.len() >= MAX_SEQUENCE_BYTES {
                self.reset_to_ground();
            } else {
                self.seq_buf.push(b);
            }
        } else {
            // 非法 CSI 字节，直接丢弃整个序列。
            self.reset_to_ground();
        }
    }

    fn dispatch_csi(
        &self,
        raw_params: &[u8],
        final_byte: u8,
        display: &mut Vec<u8>,
        actions: &mut Vec<SanitizedAction>,
    ) {
        let Ok(params) = std::str::from_utf8(raw_params) else {
            return;
        };

        // 拦截 CSI 6 n / CSI ? 6 n 光标位置查询，由 Rust 侧按 vt100 坐标有界代答。
        if final_byte == b'n' && matches!(params, "6" | "?6") {
            flush_display(display, actions);
            actions.push(SanitizedAction::DsrCursorQuery);
            return;
        }

        // 显式枚举的 DEC 私有模式 CSI（?1/?7/?25/?47/?1049/?2004 的 h/l）。
        if matches!(final_byte, b'h' | b'l')
            && let Some(private_list) = params.strip_prefix('?')
        {
            let kept: Vec<&str> = private_list
                .split(';')
                .filter(|item| ALLOWED_DEC_PRIVATE_MODES.contains(item))
                .collect();
            if !kept.is_empty() {
                display.extend_from_slice(b"\x1b[?");
                display.extend_from_slice(kept.join(";").as_bytes());
                display.push(final_byte);
            }
            return;
        }

        // SGR（支持 ; 与 : 子参数，如真彩色与下划线样式）。
        if final_byte == b'm'
            && params
                .bytes()
                .all(|c| c.is_ascii_digit() || c == b';' || c == b':')
        {
            display.extend_from_slice(b"\x1b[");
            display.extend_from_slice(raw_params);
            display.push(b'm');
            return;
        }

        // 标准无私有前缀 CSI（光标移动、清屏/清行、滚动区、增删行列/字符、保存恢复光标）。
        let is_standard_csi = matches!(
            final_byte,
            b'A' | b'B'
                | b'C'
                | b'D'
                | b'E'
                | b'F'
                | b'G'
                | b'H'
                | b'f'
                | b'd'
                | b'J'
                | b'K'
                | b'L'
                | b'M'
                | b'P'
                | b'@'
                | b'X'
                | b'S'
                | b'T'
                | b'r'
                | b's'
                | b'u'
        );
        if is_standard_csi && params.bytes().all(|c| c.is_ascii_digit() || c == b';') {
            display.extend_from_slice(b"\x1b[");
            display.extend_from_slice(raw_params);
            display.push(final_byte);
        }
    }

    fn step_osc(
        &mut self,
        b: u8,
        esc_seen: bool,
        display: &mut Vec<u8>,
        actions: &mut Vec<SanitizedAction>,
    ) {
        if esc_seen {
            if b == b'\\' {
                let raw = std::mem::take(&mut self.seq_buf);
                self.mode = ParserMode::Ground;
                self.dispatch_osc(&raw, display, actions);
            } else {
                // 非 ST：丢弃未闭合 OSC，并按新 ESC 后的字节重新处理。
                self.seq_buf.clear();
                self.mode = ParserMode::Escape;
                self.step_escape(b, display);
            }
            return;
        }

        if b == 0x07 {
            let raw = std::mem::take(&mut self.seq_buf);
            self.mode = ParserMode::Ground;
            self.dispatch_osc(&raw, display, actions);
            return;
        }
        if b == 0x1B {
            self.mode = ParserMode::Osc { esc_seen: true };
            return;
        }
        if self.seq_buf.len() >= MAX_SEQUENCE_BYTES {
            self.reset_to_ground();
        } else {
            self.seq_buf.push(b);
        }
    }

    fn dispatch_osc(&self, raw: &[u8], display: &mut Vec<u8>, actions: &mut Vec<SanitizedAction>) {
        let Ok(text) = std::str::from_utf8(raw) else {
            return;
        };
        let Some((code, rest)) = text.split_once(';') else {
            return;
        };
        if code == "633" {
            if let Some(event) = parse_osc633(rest) {
                flush_display(display, actions);
                actions.push(SanitizedAction::Osc633(event));
            }
            return;
        }
        if code == "8" && self.config.allow_osc8_hyperlinks {
            emit_safe_osc8(rest, display);
        }
    }

    fn step_ignore_string(&mut self, b: u8, esc_seen: bool, len: usize) {
        if esc_seen {
            if b == b'\\' {
                self.reset_to_ground();
            } else if b == 0x1B {
                self.mode = ParserMode::IgnoreString {
                    esc_seen: true,
                    len,
                };
            } else {
                self.mode = ParserMode::IgnoreString {
                    esc_seen: false,
                    len: len.saturating_add(1),
                };
            }
            return;
        }
        if b == 0x07 {
            self.reset_to_ground();
        } else if b == 0x1B {
            self.mode = ParserMode::IgnoreString {
                esc_seen: true,
                len,
            };
        } else if len >= MAX_SEQUENCE_BYTES {
            self.reset_to_ground();
        } else {
            self.mode = ParserMode::IgnoreString {
                esc_seen: false,
                len: len.saturating_add(1),
            };
        }
    }
}

fn emit_safe_osc8(rest: &str, display: &mut Vec<u8>) {
    let Some((raw_params, uri)) = rest.split_once(';') else {
        return;
    };
    if uri.bytes().any(|b| b <= 0x20 || b == 0x7F) {
        return;
    }
    let uri_allowed = uri.is_empty() || has_allowed_osc8_scheme(uri);
    if !uri_allowed {
        return;
    }
    let safe_params = sanitize_osc8_params(raw_params);
    display.extend_from_slice(b"\x1b]8;");
    display.extend_from_slice(safe_params.as_bytes());
    display.push(b';');
    display.extend_from_slice(uri.as_bytes());
    display.push(0x07);
}

fn has_allowed_osc8_scheme(uri: &str) -> bool {
    ALLOWED_OSC8_SCHEMES.iter().any(|scheme| {
        uri.len() >= scheme.len()
            && uri.is_char_boundary(scheme.len())
            && uri[..scheme.len()].eq_ignore_ascii_case(scheme)
    })
}

fn sanitize_osc8_params(raw: &str) -> String {
    let mut kept = Vec::new();
    for pair in raw.split(':') {
        if let Some(id_val) = pair.strip_prefix("id=")
            && !id_val.is_empty()
            && id_val.len() <= 64
            && id_val
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.'))
        {
            kept.push(pair);
        }
    }
    kept.join(":")
}

fn flush_display(display: &mut Vec<u8>, actions: &mut Vec<SanitizedAction>) {
    if !display.is_empty() {
        actions.push(SanitizedAction::Display(std::mem::take(display)));
    }
}

const fn utf8_expected_len(first: u8) -> usize {
    if first < 0xE0 {
        2
    } else if first < 0xF0 {
        3
    } else {
        4
    }
}

/// 对 `vt100::Screen::contents_formatted()` 产出的重放串执行同一转义白名单校验。
#[must_use]
pub fn sanitize_replay_ansi(raw: &str, config: SanitizerConfig) -> String {
    let mut sanitizer = OutputSanitizer::new(config);
    let mut out = Vec::with_capacity(raw.len());
    for action in sanitizer.feed(raw.as_bytes()) {
        if let SanitizedAction::Display(bytes) = action {
            out.extend_from_slice(&bytes);
        }
    }
    String::from_utf8_lossy(&out).into_owned()
}

/// 净化单行回显命令文本：剥离一切转义序列（含 OSC 52 / CSI / DEC 私有模式）与控制字符，将换行折叠为空格。
#[must_use]
pub fn sanitize_echo_command(command: &str) -> String {
    // 先借白名单过滤器吞掉全部 OSC/DCS/APC/PM/非白名单序列 payload，再移除所有残留合法转义与控制字符。
    let filtered = sanitize_replay_ansi(command, SanitizerConfig::default());
    let mut out = String::with_capacity(filtered.len());
    let mut chars = filtered.chars().peekable();
    while let Some(ch) = chars.next() {
        if ch == '\x1b' {
            match chars.peek().copied() {
                Some('[') => {
                    let _ = chars.next();
                    for c in chars.by_ref() {
                        if ('@'..='~').contains(&c) {
                            break;
                        }
                    }
                }
                Some(_) => {
                    let _ = chars.next();
                }
                None => {}
            }
            continue;
        }
        if matches!(ch, '\r' | '\n' | '\t') {
            out.push(' ');
        } else if !ch.is_control() {
            out.push(ch);
        }
    }
    out
}

/// 构造 `CSI 6 n` 对应的光标位置应答字节 `ESC[<row>;<col>R`（1-based 坐标）。
#[must_use]
pub fn format_dsr_cursor_reply(row_1based: u16, col_1based: u16) -> Vec<u8> {
    format!("\x1b[{row_1based};{col_1based}R").into_bytes()
}
