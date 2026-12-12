import { Terminal } from "@xterm/xterm";
import { describe, expect, it } from "vitest";

import {
  installTerminalQueryBlocker,
  sanitizeTerminalUserInput,
  splitTerminalInputChunks,
} from "./terminal-input-filter";

function writeAsync(term: Terminal, data: string): Promise<void> {
  return new Promise((resolve) => {
    term.write(data, () => resolve());
  });
}

function hasLoneSurrogate(text: string): boolean {
  for (let i = 0; i < text.length; i += 1) {
    const code = text.charCodeAt(i);
    if (code >= 0xd800 && code <= 0xdbff) {
      const next = text.charCodeAt(i + 1);
      if (next < 0xdc00 || next > 0xdfff) return true;
      i += 1;
    } else if (code >= 0xdc00 && code <= 0xdfff) {
      return true;
    }
  }
  return false;
}

describe("terminal-input-filter：响应序列过滤、普通输入透传与跨 chunk 边界", () => {
  it("过滤全类型终端自动查询应答（含私有前缀 ?、DA1/2/3、DECRPM 与 OSC 10/11/12 BEL/ST），并保留混排用户输入", () => {
    const autoResponses = [
      "\x1b[1;1R", // CPR
      "\x1b[?24;80R", // 带 ? 的扩展 CPR
      "\x1b[0n", // DSR OK
      "\x1b[?0n", // 私有 DSR
      "\x1b[?1;2c", // DA1
      "\x1b[>0;276;0c", // DA2
      "\x1b[=0;1c", // DA3
      "\x1b[2004;2$y", // 标准 DECRPM
      "\x1b[?2004;1$y", // 私有 DECRPM
      "\x1b]10;rgb:1a1a/1e1e/2626\x07", // OSC 10 BEL
      "\x1b]11;rgb:f1f1/f4f4/f8f8\x1b\\", // OSC 11 ST
      "\x1b]12;rgb:0f0f/7676/6e6e\x07", // OSC 12 BEL
    ];
    for (const seq of autoResponses) {
      expect(sanitizeTerminalUserInput(seq)).toBe("");
    }

    // 多个自动应答与用户输入穿插混排时，仅精准剥离应答保留用户输入。
    const mixed =
      "git\x1b[1;1R status\x1b]11;rgb:0000/0000/0000\x07 --short\x1b[?1;2c\r";
    expect(sanitizeTerminalUserInput(mixed)).toBe("git status --short\r");
  });

  it("普通文字、多字节中文、代理对字符、控制键、功能键、Alt 组合与不完整 ESC 均原样透传", () => {
    const astralPair = String.fromCodePoint(0x1f680);
    const passThroughSamples = [
      "cargo test --workspace\r",
      `中文输入 ${astralPair} 𠮷\n`,
      "\x03", // Ctrl+C
      "\x04", // Ctrl+D
      "\x1a", // Ctrl+Z
      "\x1b", // 独立 Escape
      "\x1b[A\x1b[B\x1b[C\x1b[D", // 方向键
      "\x1b[H\x1b[F", // Home / End
      "\x1bOP\x1b[15~", // F1 / F5
      "\x1bx", // Alt+x
      "\x1b[200~line1\nline2\x1b[201~", // 括号粘贴
      "\x1b[12;34", // 不完整 ESC 序列不误吞
    ];
    for (const sample of passThroughSamples) {
      expect(sanitizeTerminalUserInput(sample)).toBe(sample);
    }
  });

  it("installTerminalQueryBlocker 在查询序列跨多次 term.write chunk 劈裂时仍完全拦截，并放行非查询 OSC 颜色设置", async () => {
    const term = new Terminal({ cols: 80, rows: 24 });
    const disposables = installTerminalQueryBlocker(term.parser);
    const emitted: string[] = [];
    const dataSub = term.onData((chunk) => emitted.push(chunk));

    // 将各类终端查询序列刻意按跨 chunk 字节边界拆成碎片写入 xterm 解析器。
    const splitQueryChunks = [
      "\x1b[",
      "6n", // 跨 chunk DSR CSI 6 n
      "\x1b[?",
      "6n", // 跨 chunk 私有 DSR CSI ? 6 n
      "\x1b[",
      "c", // 跨 chunk DA1
      "\x1b[>",
      "0c", // 跨 chunk DA2
      "\x1b[=",
      "c", // 跨 chunk DA3
      "\x1b[20",
      "$p", // 跨 chunk DECRQM
      "\x1b[?2004",
      "$p", // 跨 chunk 私有 DECRQM
      "\x1b]10;",
      "?\x07", // 跨 chunk OSC 10 查询
      "\x1b]11;",
      "?\x1b\\", // 跨 chunk OSC 11 ST 查询
      "\x1b]12;",
      "?\x07", // 跨 chunk OSC 12 查询
    ];
    for (const part of splitQueryChunks) {
      await writeAsync(term, part);
    }
    expect(emitted).toEqual([]);

    // 非查询 OSC 11 颜色设置（data !== "?"）不应被查询拦截器误判为已消费，可由后续处理器接收。
    const observedOsc11: string[] = [];
    const downstreamOsc = term.parser.registerOscHandler(11, (data) => {
      observedOsc11.push(data);
      return true;
    });
    await writeAsync(term, "\x1b]11;rgb:1212/1515/1c1c\x07");
    expect(observedOsc11).toEqual(["rgb:1212/1515/1c1c"]);

    // 卸载全部 disposable 不抛错。
    downstreamOsc.dispose();
    dataSub.dispose();
    for (const d of disposables) d.dispose();
    term.dispose();
  });

  it("splitTerminalInputChunks 在 UTF-8 字节边界与 UTF-16 代理对边界安全分片，默认 16 KiB 上限准确", () => {
    const encoder = new TextEncoder();

    // 1. 4 字节增补平面字符与扩展汉字（UTF-16 代理对）跨 5 字节边界切分，严禁劈裂代理对或超限。
    const astralA = String.fromCodePoint(0x1f680);
    const astralB = String.fromCodePoint(0x1f9ea);
    const astral = `a${astralA}b𠮷c${astralB}d`;
    const astralChunks = splitTerminalInputChunks(astral, 5);
    expect(astralChunks.join("")).toBe(astral);
    expect(astralChunks.length).toBeGreaterThan(1);
    for (const chunk of astralChunks) {
      expect(encoder.encode(chunk).length).toBeLessThanOrEqual(5);
      expect(hasLoneSurrogate(chunk)).toBe(false);
    }

    // 2. 恰好等于上限不切分，超出 1 字节切分为 2 片（验证默认 16 KiB 边界）。
    const exact16k = "x".repeat(16 * 1024);
    expect(splitTerminalInputChunks(exact16k)).toEqual([exact16k]);
    const over16k = `${exact16k}y`;
    const overChunks = splitTerminalInputChunks(over16k);
    expect(overChunks).toEqual([exact16k, "y"]);

    // 3. 单字符 UTF-8 字节数大于 maxBytes 时不死循环，独立成片保留完整码点。
    const oversized = splitTerminalInputChunks(`${astralA}A中`, 2);
    expect(oversized).toEqual([astralA, "A", "中"]);
    for (const chunk of oversized) {
      expect(hasLoneSurrogate(chunk)).toBe(false);
    }

    // 4. 空字符串返回空数组。
    expect(splitTerminalInputChunks("")).toEqual([]);
  });
});
