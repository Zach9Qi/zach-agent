// @vitest-environment node
import { describe, expect, it } from "vitest";

import { parseStructuredDiffPayload } from "./structured-diff";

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
        JSON.stringify({
          hunks: [{ oldStart: 1, newStart: 1, lines: [{ kind: "bad", text: "x" }] }],
        }),
      ),
    ).toBeNull();
  });
});
