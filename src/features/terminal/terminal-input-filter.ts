import type { IDisposable, IParser } from "@xterm/xterm";

import type { Platform } from "@/types/ipc-common";

// 与 Rust 端 terminal_write_input 单次写入 16 KiB 上限对齐（ADR-0026 第 4 节）。
const MAX_WRITE_CHUNK_BYTES = 16 * 1024;
const UTF8_ENCODER = new TextEncoder();

// 匹配终端模拟器自动生成的设备查询响应（DSR/CPR、DA1/DA2/DA3、DECRPM、OSC 10/11/12 颜色应答），
// 绝不匹配用户输入键位（如普通文字、Enter、Ctrl+C、独立 Escape、方向键 CSI A/B/C/D 或括号粘贴 CSI 200~）。
// eslint-disable-next-line no-control-regex -- 终端控制序列协议本身以 ESC (0x1b) / BEL (0x07) 为界定符
const AUTO_QUERY_RESPONSE_RE = /\x1b(?:\[\??\d+(?:;\d+)*R|\[\??\d+n|\[[?>=][\d;]*c|\[\??\d+;\d+\$y|\]1[012];rgb:[^\x07\x1b]*(?:\x07|\x1b\\))/g;

/**
 * 过滤掉终端自动查询应答载荷，只保留用户真实输入与控制按键序列（ADR-0026 第 3 节）。
 */
export function sanitizeTerminalUserInput(raw: string): string {
  if (!raw.includes("\x1b")) return raw;
  return raw.replace(AUTO_QUERY_RESPONSE_RE, "");
}

/**
 * 在 xterm.js 解析器层拦截会触发前端自动回注 stdin 的终端查询序列（DSR/DA/DECRQM/OSC 颜色查询），
 * 由 Rust 端有界代答 CSI 6 n，前端零自动应答回写（ADR-0026 第 3 节）。
 */
export function installTerminalQueryBlocker(parser: IParser): IDisposable[] {
  const block = () => true;
  return [
    // DSR（设备状态/光标位置查询 CSI 5 n / CSI 6 n / CSI ? 6 n）
    parser.registerCsiHandler({ final: "n" }, block),
    parser.registerCsiHandler({ prefix: "?", final: "n" }, block),
    // DA1 / DA2 / DA3（设备属性查询 CSI c / CSI > c / CSI = c）
    parser.registerCsiHandler({ final: "c" }, block),
    parser.registerCsiHandler({ prefix: ">", final: "c" }, block),
    parser.registerCsiHandler({ prefix: "=", final: "c" }, block),
    // DECRQM（模式状态查询 CSI Ps $ p / CSI ? Ps $ p）
    parser.registerCsiHandler({ intermediates: "$", final: "p" }, block),
    parser.registerCsiHandler({ prefix: "?", intermediates: "$", final: "p" }, block),
    // OSC 10 / 11 / 12 颜色查询（如 OSC 11 ; ? BEL）
    parser.registerOscHandler(10, (data) => data === "?"),
    parser.registerOscHandler(11, (data) => data === "?"),
    parser.registerOscHandler(12, (data) => data === "?"),
  ];
}

/** 按 UTF-8 字节长度安全切分大段粘贴，保证每片不超过后端 16 KiB 写入限制且不劈裂代理对。 */
export function splitTerminalInputChunks(
  text: string,
  maxBytes: number = MAX_WRITE_CHUNK_BYTES,
): string[] {
  if (text.length === 0) return [];
  if (UTF8_ENCODER.encode(text).length <= maxBytes) {
    return [text];
  }
  const chunks: string[] = [];
  let current = "";
  let currentBytes = 0;
  for (const ch of text) {
    const chBytes = UTF8_ENCODER.encode(ch).length;
    if (currentBytes + chBytes > maxBytes && current.length > 0) {
      chunks.push(current);
      current = ch;
      currentBytes = chBytes;
    } else {
      current += ch;
      currentBytes += chBytes;
    }
  }
  if (current.length > 0) {
    chunks.push(current);
  }
  return chunks;
}

/** 与 use-right-pane.ts 同口径的右栏开关快捷键判定（Ctrl+J / macOS Cmd+J）。 */
export function isRightPaneToggleKey(
  event: Pick<KeyboardEvent, "key" | "ctrlKey" | "metaKey" | "altKey" | "shiftKey" | "isComposing">,
  platform: Platform | null,
): boolean {
  if (event.isComposing || event.altKey || event.shiftKey) return false;
  if (event.key.toLowerCase() !== "j") return false;
  if (platform === "macos") return event.metaKey && !event.ctrlKey;
  if (platform === null) return event.ctrlKey !== event.metaKey;
  return event.ctrlKey && !event.metaKey;
}
