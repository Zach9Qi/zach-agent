// @vitest-environment node
import { describe, expect, it } from "vitest";

import {
  MAX_DIFF_LINES,
  annotateUnifiedDiffRows,
  computeInlineCharDiff,
  diffLines,
  pairDiffLinesToSplitRows,
  parseStructuredDiffPayload,
} from "./line-diff";

describe("parseStructuredDiffPayload 结构化后端 JSON diff 解析", () => {
  it("合法 payload 正常解析，非法 JSON 或结构残缺返回 null", () => {
    const valid = JSON.stringify({
      hunks: [
        {
          oldStart: 10,
          newStart: 10,
          lines: [
            { kind: "same", text: "fn main() {" },
            { kind: "del", text: "  old();" },
            { kind: "add", text: "  new();" },
          ],
        },
      ],
    });
    expect(parseStructuredDiffPayload(valid)).toEqual([
      {
        oldStart: 10,
        newStart: 10,
        lines: [
          { kind: "same", text: "fn main() {" },
          { kind: "del", text: "  old();" },
          { kind: "add", text: "  new();" },
        ],
      },
    ]);
    expect(parseStructuredDiffPayload("not-json")).toBeNull();
    expect(parseStructuredDiffPayload(JSON.stringify({ hunks: [{ oldStart: "1" }] }))).toBeNull();
    expect(
      parseStructuredDiffPayload(
        JSON.stringify({ hunks: [{ oldStart: 1, newStart: 1, lines: [{ kind: "bad", text: "x" }] }] }),
      ),
    ).toBeNull();
  });
});

describe("diffLines 按行 LCS 差异", () => {
  it("纯新增：旧文为空时全部为新增行", () => {
    expect(diffLines("", "a\nb")).toEqual([
      { kind: "add", text: "a" },
      { kind: "add", text: "b" },
    ]);
  });

  it("纯删除：新文为空时全部为删除行", () => {
    expect(diffLines("a\nb", "")).toEqual([
      { kind: "del", text: "a" },
      { kind: "del", text: "b" },
    ]);
  });

  it("混合修改：保留公共行为上下文，删除行排在同位置新增行之前，兼容 CRLF", () => {
    expect(diffLines("fn a() {\r\n  old();\r\n}", "fn a() {\n  new();\n  extra();\n}")).toEqual([
      { kind: "same", text: "fn a() {" },
      { kind: "del", text: "  old();" },
      { kind: "add", text: "  new();" },
      { kind: "add", text: "  extra();" },
      { kind: "same", text: "}" },
    ]);
  });

  it("完全相同：全部为上下文行", () => {
    expect(diffLines("x\ny", "x\ny")).toEqual([
      { kind: "same", text: "x" },
      { kind: "same", text: "y" },
    ]);
  });

  it(`任一侧超过 ${MAX_DIFF_LINES} 行时不计算差异，返回 null 由展示层降级`, () => {
    const atLimit = Array.from({ length: MAX_DIFF_LINES }, (_, i) => `l${i}`).join("\n");
    const overLimit = `${atLimit}\nextra`;
    expect(MAX_DIFF_LINES).toBe(400);
    expect(diffLines(atLimit, atLimit)).toHaveLength(MAX_DIFF_LINES);
    expect(diffLines(overLimit, "a")).toBeNull();
    expect(diffLines("a", overLimit)).toBeNull();
  });
});

describe("T-096 Split 配对、Unified 行号注解与行内字符级差异", () => {
  it("computeInlineCharDiff 精确裁剪前后公共缀并高亮中段变化（兼容中文 Unicode）", () => {
    const res = computeInlineCharDiff("    items.iter().count() as u32", "    items.iter().sum()");
    expect(res.oldSegments).toEqual([
      { text: "    items.iter().", changed: false },
      { text: "count", changed: true },
      { text: "()", changed: false },
      { text: " as u32", changed: true },
    ]);
    expect(res.newSegments).toEqual([
      { text: "    items.iter().", changed: false },
      { text: "sum", changed: true },
      { text: "()", changed: false },
    ]);

    const cjk = computeInlineCharDiff("状态：运行中", "状态：已完成");
    expect(cjk.oldSegments).toEqual([
      { text: "状态：", changed: false },
      { text: "运行中", changed: true },
    ]);
    expect(cjk.newSegments).toEqual([
      { text: "状态：", changed: false },
      { text: "已完成", changed: true },
    ]);
  });

  it("pairDiffLinesToSplitRows 成对对齐连续删改并在单侧多余行填 null 空占位槽", () => {
    const rows = pairDiffLinesToSplitRows(
      [
        { kind: "same", text: "const limit = 2000;" },
        { kind: "del", text: "const a = 1;" },
        { kind: "del", text: "const b = 2;" },
        { kind: "add", text: "const a = 2;" },
      ],
      42,
      42,
    );
    expect(rows).toEqual([
      {
        left: { kind: "same", lineNo: 42, text: "const limit = 2000;" },
        right: { kind: "same", lineNo: 42, text: "const limit = 2000;" },
      },
      {
        left: {
          kind: "del",
          lineNo: 43,
          text: "const a = 1;",
          inlineSegments: [
            { text: "const a = ", changed: false },
            { text: "1", changed: true },
            { text: ";", changed: false },
          ],
        },
        right: {
          kind: "add",
          lineNo: 43,
          text: "const a = 2;",
          inlineSegments: [
            { text: "const a = ", changed: false },
            { text: "2", changed: true },
            { text: ";", changed: false },
          ],
        },
      },
      {
        left: { kind: "del", lineNo: 44, text: "const b = 2;" },
        right: null,
      },
    ]);
  });

  it("annotateUnifiedDiffRows 输出正确旧/新行号槽位及成对行内差异", () => {
    const rows = annotateUnifiedDiffRows(
      [
        { kind: "same", text: "fn total() {" },
        { kind: "del", text: "  old()" },
        { kind: "add", text: "  new()" },
        { kind: "add", text: "  extra()" },
      ],
      10,
      20,
    );
    expect(rows.map((r) => [r.kind, r.oldLineNo, r.newLineNo])).toEqual([
      ["same", 10, 20],
      ["del", 11, null],
      ["add", null, 21],
      ["add", null, 22],
    ]);
    expect(rows[1]?.inlineSegments).toEqual([
      { text: "  ", changed: false },
      { text: "old", changed: true },
      { text: "()", changed: false },
    ]);
    expect(rows[2]?.inlineSegments).toEqual([
      { text: "  ", changed: false },
      { text: "new", changed: true },
      { text: "()", changed: false },
    ]);
    expect(rows[3]?.inlineSegments).toBeUndefined();
  });
});
