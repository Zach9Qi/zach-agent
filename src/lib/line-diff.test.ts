// @vitest-environment node
import { describe, expect, it } from "vitest";

import { MAX_DIFF_LINES, diffLines, parseStructuredDiffPayload } from "./line-diff";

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
