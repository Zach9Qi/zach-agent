// @vitest-environment node
import { describe, expect, it } from "vitest";

import {
  MAX_HIGHLIGHT_BYTES,
  MAX_HIGHLIGHT_LINES,
  MAX_HIGHLIGHT_LINE_LENGTH,
  highlightCodeToLineRuns,
  mergeLineTokensWithDiff,
} from "./highlight-lines";
import { REGISTERED_LANGUAGES, resolveHighlightLanguage } from "./languages";

describe("code-highlight 语言解析", () => {
  it("已静态注册全部 14 种核心工程语言", () => {
    expect(REGISTERED_LANGUAGES).toHaveLength(14);
    expect(REGISTERED_LANGUAGES).toEqual([
      "rust",
      "typescript",
      "javascript",
      "json",
      "ini",
      "markdown",
      "css",
      "python",
      "bash",
      "powershell",
      "yaml",
      "xml",
      "sql",
      "diff",
    ]);
  });

  it("支持文件路径扩展名、特殊文件名（Windows/POSIX）与 Markdown fence 标签", () => {
    expect(resolveHighlightLanguage("crates/tool-fs/src/read.rs")).toBe("rust");
    expect(resolveHighlightLanguage("C:\\repo\\src\\App.tsx")).toBe("typescript");
    expect(resolveHighlightLanguage("Cargo.toml")).toBe("ini");
    expect(resolveHighlightLanguage("Dockerfile")).toBe("bash");
    expect(resolveHighlightLanguage("Makefile")).toBe("bash");
    expect(resolveHighlightLanguage("scripts/deploy.ps1")).toBe("powershell");
    expect(resolveHighlightLanguage("pwsh")).toBe("powershell");
    expect(resolveHighlightLanguage("yml")).toBe("yaml");
    expect(resolveHighlightLanguage("html")).toBe("xml");
    // 含空格与语言名相同首目录的路径仍应按真实扩展名识别，不被首目录名误导
    expect(resolveHighlightLanguage("rust notes/app.ts")).toBe("typescript");
    expect(resolveHighlightLanguage("sql migrations\\001.json")).toBe("json");
    expect(resolveHighlightLanguage("unknown.xyz")).toBeNull();
    expect(resolveHighlightLanguage("")).toBeNull();
    expect(resolveHighlightLanguage(null)).toBeNull();
  });
});

describe("code-highlight 逐行 AST 分词与性能熔断", () => {
  it("跨行块注释与多行字符串在每行独立闭合且保留对应 .hljs-* 类名", () => {
    const rust = [
      "/* first line",
      "   second line */",
      "pub fn add(a: i32) -> i32 {",
      "    a + 1",
      "}",
    ].join("\n");
    const runs = highlightCodeToLineRuns(rust, "src/lib.rs");
    expect(runs).toHaveLength(5);
    expect(runs.map((row) => row.map((t) => t.text).join(""))).toEqual([
      "/* first line",
      "   second line */",
      "pub fn add(a: i32) -> i32 {",
      "    a + 1",
      "}",
    ]);
    expect(runs[0]?.some((t) => t.classes?.includes("hljs-comment"))).toBe(true);
    expect(runs[1]?.some((t) => t.classes?.includes("hljs-comment"))).toBe(true);
    expect(runs[2]?.some((t) => t.classes?.includes("hljs-keyword"))).toBe(true);
    expect(runs[2]?.some((t) => t.classes?.includes("hljs-title") && t.classes?.includes("function_"))).toBe(true);
    expect(runs[3]?.some((t) => t.classes?.includes("hljs-number"))).toBe(true);
  });

  it("空行与 CRLF 输入能保持精确行数与无 \\r 文本", () => {
    const runs = highlightCodeToLineRuns("const a = 1;\r\n\r\nconst b = 'x';", "ts");
    expect(runs).toHaveLength(3);
    expect(runs[1]).toEqual([]);
    expect(runs.map((row) => row.map((t) => t.text).join(""))).toEqual([
      "const a = 1;",
      "",
      "const b = 'x';",
    ]);
  });

  it("未知扩展名与三项熔断条件（>64 KiB / >1500 行 / 单行 >2000 字符）无损降级纯文本", () => {
    const unknownRuns = highlightCodeToLineRuns("fn main() {}", "notes.bin");
    expect(unknownRuns).toEqual([[{ text: "fn main() {}" }]]);

    const overLines = Array.from({ length: MAX_HIGHLIGHT_LINES + 1 }, (_, i) => `let x = ${i};`).join("\n");
    const overLinesRuns = highlightCodeToLineRuns(overLines, "test.rs");
    expect(overLinesRuns).toHaveLength(MAX_HIGHLIGHT_LINES + 1);
    expect(overLinesRuns[0]).toEqual([{ text: "let x = 0;" }]);

    const overBytes = Array.from({ length: 1000 }, () => "const v = 'abcdefghijabcdefghijabcdefghijabcdefghijabcdefghijabcdefg';").join("\n");
    expect(new TextEncoder().encode(overBytes).byteLength).toBeGreaterThan(MAX_HIGHLIGHT_BYTES);
    const overBytesRuns = highlightCodeToLineRuns(overBytes, "test.ts");
    expect(overBytesRuns[0]?.[0]?.classes).toBeUndefined();

    const overSingleLine = `const s = "${"a".repeat(MAX_HIGHLIGHT_LINE_LENGTH)}";`;
    expect(overSingleLine.length).toBeGreaterThan(MAX_HIGHLIGHT_LINE_LENGTH);
    const overSingleRuns = highlightCodeToLineRuns(overSingleLine, "test.ts");
    expect(overSingleRuns).toEqual([[{ text: overSingleLine }]]);
  });

  it("mergeLineTokensWithDiff 将语法类与行内字符级变更区间精确合并且无内容损失", () => {
    const text = "let count = 42;";
    const [tokens = []] = highlightCodeToLineRuns(text, "test.ts");
    const merged = mergeLineTokensWithDiff(text, tokens, [
      { text: "let count = ", changed: false },
      { text: "42", changed: true },
      { text: ";", changed: false },
    ]);
    expect(merged.map((m) => m.text).join("")).toBe(text);
    const changed = merged.filter((m) => m.changed);
    expect(changed).toHaveLength(1);
    expect(changed[0]?.text).toBe("42");
    expect(changed[0]?.classes).toContain("hljs-number");
  });
});
