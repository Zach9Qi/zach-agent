// @vitest-environment node
import { describe, expect, it } from "vitest";

import { findEdgeEnabledIndex, findNextEnabledIndex } from "./option-navigation";

describe("option-navigation 键盘选项漫游辅助", () => {
  it("跳过禁用项并循环回绕，空列表与全禁用返回 -1", () => {
    const items = [{ disabled: true }, { disabled: false }, { disabled: true }, {}];
    expect(findNextEnabledIndex(items, 1, 1)).toBe(3);
    expect(findNextEnabledIndex(items, 3, 1)).toBe(1);
    expect(findNextEnabledIndex(items, 1, -1)).toBe(3);
    expect(findEdgeEnabledIndex(items, true)).toBe(1);
    expect(findEdgeEnabledIndex(items, false)).toBe(3);

    expect(findNextEnabledIndex([], 0, 1)).toBe(-1);
    expect(findEdgeEnabledIndex([], true)).toBe(-1);
    expect(findNextEnabledIndex([{ disabled: true }, { disabled: true }], 0, 1)).toBe(-1);
    expect(findEdgeEnabledIndex([{ disabled: true }], false)).toBe(-1);
  });
});
