// @vitest-environment node
import { describe, expect, it } from "vitest";

import { isRightPaneToggleKey, matchesRightPaneShortcut } from "./workbench-shortcuts";

const BASE = {
  key: "j",
  ctrlKey: false,
  metaKey: false,
  altKey: false,
  shiftKey: false,
  isComposing: false,
};

describe("workbench-shortcuts：工作面板 Ctrl/Cmd+J 快捷键判定", () => {
  it("按平台精确判定基础键位，忽略大小写差异并排除修饰键混按与 IME 合成态", () => {
    expect(isRightPaneToggleKey({ ...BASE, ctrlKey: true }, "windows")).toBe(true);
    expect(isRightPaneToggleKey({ ...BASE, key: "J", ctrlKey: true }, "linux")).toBe(true);
    expect(isRightPaneToggleKey({ ...BASE, metaKey: true }, "windows")).toBe(false);
    expect(isRightPaneToggleKey({ ...BASE, metaKey: true }, "macos")).toBe(true);
    expect(isRightPaneToggleKey({ ...BASE, ctrlKey: true }, "macos")).toBe(false);
    expect(isRightPaneToggleKey({ ...BASE, ctrlKey: true, metaKey: true }, null)).toBe(false);
    expect(isRightPaneToggleKey({ ...BASE, ctrlKey: true }, null)).toBe(true);
    expect(isRightPaneToggleKey({ ...BASE, metaKey: true }, null)).toBe(true);
    expect(isRightPaneToggleKey({ ...BASE, ctrlKey: true, isComposing: true }, "windows")).toBe(
      false,
    );
    expect(isRightPaneToggleKey({ ...BASE, ctrlKey: true, shiftKey: true }, "windows")).toBe(false);
    expect(isRightPaneToggleKey({ ...BASE, ctrlKey: true, altKey: true }, "windows")).toBe(false);
  });

  it("全局快捷键匹配额外排除 defaultPrevented 与 repeat 长按连发", () => {
    expect(matchesRightPaneShortcut({ ...BASE, ctrlKey: true }, "windows")).toBe(true);
    expect(
      matchesRightPaneShortcut({ ...BASE, ctrlKey: true, defaultPrevented: true }, "windows"),
    ).toBe(false);
    expect(matchesRightPaneShortcut({ ...BASE, ctrlKey: true, repeat: true }, "windows")).toBe(
      false,
    );
  });
});
