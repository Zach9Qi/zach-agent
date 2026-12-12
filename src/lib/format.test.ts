// @vitest-environment node
import { describe, expect, it } from "vitest";

import {
  firstNonEmptyLine,
  formatDuration,
  formatExactDuration,
  formatLiveDuration,
  pad2,
  parseBoundedIntInput,
} from "./format";

describe("format 通用格式化与有界整数解析", () => {
  it("pad2 补足至少两位数字", () => {
    expect(pad2(0)).toBe("00");
    expect(pad2(5)).toBe("05");
    expect(pad2(12)).toBe("12");
    expect(pad2(105)).toBe("105");
  });

  it("formatDuration / formatExactDuration / formatLiveDuration 覆盖自适应分档与进位边界", () => {
    expect(formatDuration(0)).toBe("0ms");
    expect(formatDuration(-50)).toBe("0ms");
    expect(formatDuration(Number.NaN)).toBe("0ms");
    expect(formatDuration(Number.POSITIVE_INFINITY)).toBe("0ms");
    expect(formatDuration(420)).toBe("420ms");
    expect(formatDuration(999.4)).toBe("999ms");
    expect(formatDuration(999.5)).toBe("1.0s");
    expect(formatDuration(1_234)).toBe("1.2s");
    expect(formatDuration(18_400)).toBe("18.4s");
    expect(formatDuration(59_940)).toBe("59.9s");
    expect(formatDuration(59_950)).toBe("1m 00s");
    expect(formatDuration(84_000)).toBe("1m 24s");
    expect(formatDuration(135_000)).toBe("2m 15s");
    expect(formatDuration(3_599_400)).toBe("59m 59s");
    expect(formatDuration(3_599_500)).toBe("1h 00m");
    expect(formatDuration(3_912_000)).toBe("1h 05m");
    expect(formatDuration(7_169_500)).toBe("2h 00m");

    expect(formatExactDuration(420)).toBe("420ms");
    expect(formatExactDuration(59_950)).toBe("1m 00s");
    expect(formatExactDuration(3_599_400)).toBe("59m 59s");
    expect(formatExactDuration(3_599_500)).toBe("1h 00m 00s");
    expect(formatExactDuration(3_912_000)).toBe("1h 05m 12s");

    expect(formatLiveDuration(0)).toBe("0.0s");
    expect(formatLiveDuration(-120)).toBe("0.0s");
    expect(formatLiveDuration(Number.NaN)).toBe("0.0s");
    expect(formatLiveDuration(420)).toBe("0.4s");
    expect(formatLiveDuration(12_340)).toBe("12.3s");
    expect(formatLiveDuration(59_940)).toBe("59.9s");
    expect(formatLiveDuration(59_950)).toBe("1m 00s");
    expect(formatLiveDuration(135_000)).toBe("2m 15s");
    expect(formatLiveDuration(3_599_400)).toBe("59m 59s");
    expect(formatLiveDuration(3_599_500)).toBe("1h 00m 00s");
    expect(formatLiveDuration(3_912_000)).toBe("1h 05m 12s");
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
