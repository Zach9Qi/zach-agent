import { afterEach, describe, expect, it, vi } from "vitest";

import {
  clampRightPaneWidth,
  computeRightPaneBounds,
  computeSheetWidth,
  DEFAULT_RIGHT_PANE_WIDTH_PX,
  DIVIDER_WIDTH_PX,
  isNarrowWorkbench,
  MIN_CHAT_COLUMN_WIDTH_PX,
  MIN_RIGHT_PANE_WIDTH_PX,
  NARROW_WORKBENCH_BREAKPOINT_PX,
  readRightPanePreferredWidth,
  RIGHT_PANE_WIDTH_STORAGE_KEY,
  saveRightPanePreferredWidth,
  SIDEBAR_WIDTH_PX,
} from "./right-pane-layout";

afterEach(() => {
  window.localStorage.clear();
  vi.restoreAllMocks();
});

describe("right-pane-layout 几何钳位与窄屏阈值", () => {
  it("按左栏显隐计算主工作面可用宽 S = W - L", () => {
    expect(computeSheetWidth(1280, false)).toBe(1280 - SIDEBAR_WIDTH_PX);
    expect(computeSheetWidth(1280, true)).toBe(1280);
    expect(computeSheetWidth(1080, false)).toBe(832);
    expect(computeSheetWidth(880, true)).toBe(880);
    expect(computeSheetWidth(0, false)).toBe(0);
    expect(computeSheetWidth(Number.NaN, false)).toBe(0);
  });

  it("1080px 作为三栏并存与双向互斥的精确分界点", () => {
    expect(isNarrowWorkbench(NARROW_WORKBENCH_BREAKPOINT_PX - 1)).toBe(true);
    expect(isNarrowWorkbench(880)).toBe(true);
    expect(isNarrowWorkbench(NARROW_WORKBENCH_BREAKPOINT_PX)).toBe(false);
    expect(isNarrowWorkbench(1280)).toBe(false);
  });

  it("覆盖常规、1080px 临界、880px 最小窗与超宽 65% 上限的二次宽度钳位", () => {
    // 1280px 含左栏（S = 1032）：upper = min(floor(1032*0.65)=670, 1032-421=611) = 611
    expect(computeRightPaneBounds(1032)).toEqual({ min: MIN_RIGHT_PANE_WIDTH_PX, max: 611 });
    expect(clampRightPaneWidth(DEFAULT_RIGHT_PANE_WIDTH_PX, 1032)).toBe(460);
    expect(clampRightPaneWidth(200, 1032)).toBe(320);
    expect(clampRightPaneWidth(900, 1032)).toBe(611);

    // 1080px 含左栏（S = 832）：三栏并存时右栏严格钳位到 411，确保中栏 420 + 1 + 411 + 248 = 1080
    expect(computeRightPaneBounds(832)).toEqual({ min: 320, max: 411 });
    expect(clampRightPaneWidth(460, 832)).toBe(411);
    expect(SIDEBAR_WIDTH_PX + MIN_CHAT_COLUMN_WIDTH_PX + DIVIDER_WIDTH_PX + 411).toBe(1080);

    // 880px 窄屏（左栏互斥收起，S = 880）：upper = min(572, 459) = 459，中栏 420 + 1 + 459 = 880
    expect(computeRightPaneBounds(880)).toEqual({ min: 320, max: 459 });
    expect(clampRightPaneWidth(460, 880)).toBe(459);

    // 超宽 1600px 收起左栏（S = 1600）：65% 上限（1040）优先于 S - 421（1179）
    expect(computeRightPaneBounds(1600)).toEqual({ min: 320, max: 1040 });
    expect(clampRightPaneWidth(1300, 1600)).toBe(1040);

    // 极端窄浏览器视口（S = 600 < 741）：下限随上限收敛，仍保证中栏 >= 420 不溢出
    expect(computeRightPaneBounds(600)).toEqual({ min: 179, max: 179 });
    expect(clampRightPaneWidth(460, 600)).toBe(179);
  });

  it("偏好宽读写校验非法值并在受限 localStorage 下静默降级", () => {
    expect(readRightPanePreferredWidth()).toBe(DEFAULT_RIGHT_PANE_WIDTH_PX);

    saveRightPanePreferredWidth(540);
    expect(window.localStorage.getItem(RIGHT_PANE_WIDTH_STORAGE_KEY)).toBe("540");
    expect(readRightPanePreferredWidth()).toBe(540);

    for (const bad of ["", "460px", "abc", "120", "99999", "-40"]) {
      window.localStorage.setItem(RIGHT_PANE_WIDTH_STORAGE_KEY, bad);
      expect(readRightPanePreferredWidth(), bad).toBe(DEFAULT_RIGHT_PANE_WIDTH_PX);
    }

    vi.spyOn(Storage.prototype, "getItem").mockImplementation(() => {
      throw new Error("blocked");
    });
    vi.spyOn(Storage.prototype, "setItem").mockImplementation(() => {
      throw new Error("blocked");
    });
    expect(readRightPanePreferredWidth()).toBe(DEFAULT_RIGHT_PANE_WIDTH_PX);
    expect(() => saveRightPanePreferredWidth(520)).not.toThrow();
  });
});
