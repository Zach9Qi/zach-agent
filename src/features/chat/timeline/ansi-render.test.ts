// @vitest-environment node
import { describe, expect, it } from "vitest";

import { parseAnsiSegments } from "./ansi-render";

describe("ansi-render 轻量安全 ANSI SGR 解析与回车折叠", () => {
  it("纯文本快路径零拆分并完整保留换行", () => {
    expect(parseAnsiSegments("")).toEqual([]);
    expect(parseAnsiSegments("hello\nworld")).toEqual([{ text: "hello\nworld" }]);
  });

  it("将标准 16 色与亮色 SGR 映射到 --terminal-ansi-0..15 语义变量", () => {
    const segs = parseAnsiSegments(
      "\x1b[1;32mPASS\x1b[0m \x1b[90msrc/app.ts\x1b[0m \x1b[41;97mFAIL\x1b[0m",
    );
    expect(segs).toEqual([
      { text: "PASS", fg: "var(--terminal-ansi-2)", bold: true },
      { text: " " },
      { text: "src/app.ts", fg: "var(--terminal-ansi-8)" },
      { text: " " },
      { text: "FAIL", fg: "var(--terminal-ansi-15)", bg: "var(--terminal-ansi-1)" },
    ]);
  });

  it("支持 256 色（前 16 色复用主题变量、色立方与灰阶）与 24 位真彩色及冒号子参数", () => {
    const segs = parseAnsiSegments(
      "\x1b[38;5;10mA\x1b[38;5;196mB\x1b[38;5;244mC\x1b[38;2;12;34;56;48:2::200:100:50mD\x1b[0m",
    );
    expect(segs).toEqual([
      { text: "A", fg: "var(--terminal-ansi-10)" },
      { text: "B", fg: "rgb(255 0 0)" },
      { text: "C", fg: "rgb(128 128 128)" },
      { text: "D", fg: "rgb(12 34 56)", bg: "rgb(200 100 50)" },
    ]);
  });

  it("支持粗体/暗淡/斜体/下划线/反显与对应取消码（22/23/24/27/39/49）", () => {
    const segs = parseAnsiSegments(
      "\x1b[1;2;3;4;7mINV\x1b[27;22;23;24mPLAIN\x1b[32;7mSWAP\x1b[39;27mEND",
    );
    expect(segs).toEqual([
      {
        text: "INV",
        fg: "var(--terminal-bg)",
        bg: "var(--terminal-fg)",
        bold: true,
        dim: true,
        italic: true,
        underline: true,
      },
      { text: "PLAIN" },
      {
        text: "SWAP",
        fg: "var(--terminal-bg)",
        bg: "var(--terminal-ansi-2)",
      },
      { text: "END" },
    ]);
  });

  it("折叠 \\r\\n 与裸 \\r 进度条时跨 \\r 保持 SGR 样式，纯 SGR 尾帧与悬空 \\r 不抹除正文", () => {
    expect(parseAnsiSegments("a\r\nb\r\n")).toEqual([{ text: "a\nb\n" }]);
    expect(parseAnsiSegments("10%\r50%\r100%\ndone")).toEqual([{ text: "100%\ndone" }]);
    expect(parseAnsiSegments("building...\r")).toEqual([{ text: "building..." }]);

    // 跨 \r 保持前景色
    expect(parseAnsiSegments("\x1b[32mDownloading 20%\rDownloading 100%\x1b[0m")).toEqual([
      { text: "Downloading 100%", fg: "var(--terminal-ansi-2)" },
    ]);

    // 纯 SGR 尾帧仅更新状态，绝不覆盖同行可见正文
    expect(parseAnsiSegments("\x1b[32mBuilding...\r\x1b[0m\ndone")).toEqual([
      { text: "Building...", fg: "var(--terminal-ansi-2)" },
      { text: "\ndone" },
    ]);

    expect(parseAnsiSegments("Downloading 20%\r\x1b[32mDownloading 100%\x1b[0m\r\nOK")).toEqual([
      { text: "Downloading 100%", fg: "var(--terminal-ansi-2)" },
      { text: "\nOK" },
    ]);
  });

  it("安全剥离非 SGR 的 CSI/OSC 与畸形转义，且绝不吞并换行或中文字符", () => {
    const segs = parseAnsiSegments(
      "\x1b]52;c;evil\x07\x1b[2J\x1b[32m正常\x1b[0m\x1b[31\n下一行\x1b中",
    );
    expect(segs).toEqual([
      { text: "正常", fg: "var(--terminal-ansi-2)" },
      { text: "\n下一行中" },
    ]);
  });
});
