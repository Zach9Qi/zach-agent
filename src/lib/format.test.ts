// @vitest-environment node
import { describe, expect, it } from "vitest";

import { firstNonEmptyLine, pad2, parseBoundedIntInput } from "./format";

describe("format 通用格式化与有界整数解析", () => {
  it("pad2 补足至少两位数字", () => {
    expect(pad2(0)).toBe("00");
    expect(pad2(5)).toBe("05");
    expect(pad2(12)).toBe("12");
    expect(pad2(105)).toBe("105");
  });

  it("firstNonEmptyLine 提取首条非空行并裁剪空白", () => {
    expect(firstNonEmptyLine("")).toBe("");
    expect(firstNonEmptyLine("   \n\t\r\n  ")).toBe("");
    expect(firstNonEmptyLine("\n  第一行  \r\n第二行")).toBe("第一行");
  });

  it("parseBoundedIntInput 按闭区间校验非负整数并区分 allowEmpty 与中英间距", () => {
    expect(
      parseBoundedIntInput("", { min: 1, max: 1000, fieldLabel: "步数上限" }),
    ).toEqual({ ok: false, message: "步数上限须为 1 到 1000 之间的整数" });
    expect(
      parseBoundedIntInput(" 25 ", { min: 1, max: 1000, fieldLabel: "步数上限" }),
    ).toEqual({ ok: true, value: 25 });
    expect(
      parseBoundedIntInput("1001", { min: 1, max: 1000, fieldLabel: "步数上限" }),
    ).toEqual({ ok: false, message: "步数上限须为 1 到 1000 之间的整数" });
    expect(
      parseBoundedIntInput("-3", { min: 1, max: 1000, fieldLabel: "步数上限" }),
    ).toEqual({ ok: false, message: "步数上限须为 1 到 1000 之间的整数" });

    expect(
      parseBoundedIntInput("  ", {
        min: 1,
        max: 1_000_000,
        fieldLabel: "最大输出 Token",
        allowEmpty: true,
      }),
    ).toEqual({ ok: true, value: null });
    expect(
      parseBoundedIntInput("0", {
        min: 1,
        max: 1_000_000,
        fieldLabel: "最大输出 Token",
        allowEmpty: true,
      }),
    ).toEqual({ ok: false, message: "最大输出 Token 须为 1 到 1000000 之间的整数" });
  });
});
