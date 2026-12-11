import { afterEach, describe, expect, it, vi } from "vitest";

import {
  clampBottomPaneHeight,
  clampRightPaneWidth,
  computeBottomPaneBounds,
  computeRightPaneBounds,
  computeSheetWidth,
  computeWorkspaceHeight,
  DEFAULT_BOTTOM_PANE_HEIGHT_PX,
  DEFAULT_RIGHT_PANE_DOCK,
  DEFAULT_RIGHT_PANE_WIDTH_PX,
  isNarrowWorkbench,
  MIN_BOTTOM_PANE_HEIGHT_PX,
  MIN_CHAT_COLUMN_WIDTH_PX,
  MIN_CHAT_HEIGHT_PX,
  MIN_RIGHT_PANE_WIDTH_PX,
  NARROW_WORKBENCH_BREAKPOINT_PX,
  OUTER_GUTTER_PX,
  PANE_GAP_PX,
  readRightPaneDock,
  readRightPanePreferredHeight,
  readRightPanePreferredWidth,
  RIGHT_PANE_DOCK_STORAGE_KEY,
  RIGHT_PANE_HEIGHT_STORAGE_KEY,
  RIGHT_PANE_WIDTH_STORAGE_KEY,
  saveRightPaneDock,
  saveRightPanePreferredHeight,
  saveRightPanePreferredWidth,
  SIDEBAR_WIDTH_PX,
  TOP_BAR_HEIGHT_PX,
} from "./right-pane-layout";

afterEach(() => {
  window.localStorage.clear();
  vi.restoreAllMocks();
});

describe("right-pane-layout 双停靠几何钳位与 1320px 窄屏阈值", () => {
  it("按左栏显隐计算嵌面工作区可用宽 S 与可用高 H", () => {
    expect(SIDEBAR_WIDTH_PX).toBe(220);
    expect(computeSheetWidth(1400, false)).toBe(1400 - SIDEBAR_WIDTH_PX - OUTER_GUTTER_PX);
    expect(computeSheetWidth(1280, true)).toBe(1280 - OUTER_GUTTER_PX * 2);
    expect(computeSheetWidth(1320, false)).toBe(1094);
    expect(computeSheetWidth(880, true)).toBe(868);
    expect(computeSheetWidth(0, false)).toBe(0);
    expect(computeSheetWidth(Number.NaN, false)).toBe(0);

    expect(computeWorkspaceHeight(800)).toBe(800 - TOP_BAR_HEIGHT_PX - OUTER_GUTTER_PX);
    expect(computeWorkspaceHeight(560)).toBe(514);
    expect(computeWorkspaceHeight(0)).toBe(0);
  });

  it("1320px 作为右停靠三栏并存与双向互斥的精确分界点", () => {
    expect(NARROW_WORKBENCH_BREAKPOINT_PX).toBe(1320);
    expect(isNarrowWorkbench(NARROW_WORKBENCH_BREAKPOINT_PX - 1)).toBe(true);
    expect(isNarrowWorkbench(1280)).toBe(true);
    expect(isNarrowWorkbench(880)).toBe(true);
    expect(isNarrowWorkbench(NARROW_WORKBENCH_BREAKPOINT_PX)).toBe(false);
    expect(isNarrowWorkbench(1440)).toBe(false);
  });

  it("覆盖常规、1320px 临界、880px 最小窗与超宽 65% 上限的右停靠宽度钳位", () => {
    // 1400px 含 220px 左栏（S = 1174）：upper = min(floor(1174*0.65)=763, 1174-428=746) = 746
    expect(computeRightPaneBounds(1174)).toEqual({ min: MIN_RIGHT_PANE_WIDTH_PX, max: 746 });
    expect(clampRightPaneWidth(DEFAULT_RIGHT_PANE_WIDTH_PX, 1174)).toBe(480);
    expect(clampRightPaneWidth(200, 1174)).toBe(320);
    expect(clampRightPaneWidth(900, 1174)).toBe(746);

    // 1320px 含左栏（S = 1094）：upper = min(711, 666) = 666，默认 480 时中栏 606px
    expect(computeRightPaneBounds(1094)).toEqual({ min: 320, max: 666 });
    expect(clampRightPaneWidth(480, 1094)).toBe(480);
    expect(SIDEBAR_WIDTH_PX + OUTER_GUTTER_PX + MIN_CHAT_COLUMN_WIDTH_PX + PANE_GAP_PX + 666).toBe(1320);

    // 880px 最小窗（左栏互斥收起，S = 868）：upper = min(564, 440) = 440，中栏 420 + 8 + 440 + 12 = 880
    expect(computeRightPaneBounds(868)).toEqual({ min: 320, max: 440 });
    expect(clampRightPaneWidth(480, 868)).toBe(440);

    // 超宽 1600px 收起左栏（S = 1588）：65% 上限（1032）优先于 S - 428（1160）
    expect(computeRightPaneBounds(1588)).toEqual({ min: 320, max: 1032 });
    expect(clampRightPaneWidth(1300, 1588)).toBe(1032);

    // 极端窄视口（S = 600 < 748）：下限随上限收敛，仍保证中栏 >= 420 不溢出
    expect(computeRightPaneBounds(600)).toEqual({ min: 172, max: 172 });
    expect(clampRightPaneWidth(480, 600)).toBe(172);
  });

  it("覆盖底部停靠在 800px、560px 最小窗与极矮视口下的高度钳位", () => {
    // 800px 视口（H = 754）：upper = min(floor(754*0.6)=452, 754-248=506) = 452
    expect(computeBottomPaneBounds(754)).toEqual({ min: MIN_BOTTOM_PANE_HEIGHT_PX, max: 452 });
    expect(clampBottomPaneHeight(DEFAULT_BOTTOM_PANE_HEIGHT_PX, 754)).toBe(260);
    expect(clampBottomPaneHeight(100, 754)).toBe(160);
    expect(clampBottomPaneHeight(600, 754)).toBe(452);

    // 560px 最小窗高（H = 514）：upper = min(308, 266) = 266，保证上方对话区 >= 240
    expect(computeBottomPaneBounds(514)).toEqual({ min: 160, max: 266 });
    expect(clampBottomPaneHeight(260, 514)).toBe(260);
    expect(TOP_BAR_HEIGHT_PX + OUTER_GUTTER_PX + MIN_CHAT_HEIGHT_PX + PANE_GAP_PX + 266).toBe(560);

    // 极矮视口（H = 360）：upper = 112 < 160，下限随上限收敛
    expect(computeBottomPaneBounds(360)).toEqual({ min: 112, max: 112 });
    expect(clampBottomPaneHeight(260, 360)).toBe(112);
  });

  it("宽度、高度与停靠方位偏好持久化校验非法值并在受限 localStorage 下静默降级", () => {
    expect(readRightPanePreferredWidth()).toBe(DEFAULT_RIGHT_PANE_WIDTH_PX);
    expect(readRightPanePreferredHeight()).toBe(DEFAULT_BOTTOM_PANE_HEIGHT_PX);
    expect(readRightPaneDock()).toBe(DEFAULT_RIGHT_PANE_DOCK);

    saveRightPanePreferredWidth(540);
    expect(window.localStorage.getItem(RIGHT_PANE_WIDTH_STORAGE_KEY)).toBe("540");
    expect(readRightPanePreferredWidth()).toBe(540);

    saveRightPanePreferredHeight(310);
    expect(window.localStorage.getItem(RIGHT_PANE_HEIGHT_STORAGE_KEY)).toBe("310");
    expect(readRightPanePreferredHeight()).toBe(310);

    saveRightPaneDock("bottom");
    expect(window.localStorage.getItem(RIGHT_PANE_DOCK_STORAGE_KEY)).toBe("bottom");
    expect(readRightPaneDock()).toBe("bottom");

    for (const bad of ["", "480px", "abc", "120", "99999", "-40"]) {
      window.localStorage.setItem(RIGHT_PANE_WIDTH_STORAGE_KEY, bad);
      expect(readRightPanePreferredWidth(), bad).toBe(DEFAULT_RIGHT_PANE_WIDTH_PX);
      window.localStorage.setItem(RIGHT_PANE_HEIGHT_STORAGE_KEY, bad);
      expect(readRightPanePreferredHeight(), bad).toBe(DEFAULT_BOTTOM_PANE_HEIGHT_PX);
    }

    window.localStorage.setItem(RIGHT_PANE_DOCK_STORAGE_KEY, "left");
    expect(readRightPaneDock()).toBe(DEFAULT_RIGHT_PANE_DOCK);

    vi.spyOn(Storage.prototype, "getItem").mockImplementation(() => {
      throw new Error("blocked");
    });
    vi.spyOn(Storage.prototype, "setItem").mockImplementation(() => {
      throw new Error("blocked");
    });
    expect(readRightPanePreferredWidth()).toBe(DEFAULT_RIGHT_PANE_WIDTH_PX);
    expect(readRightPanePreferredHeight()).toBe(DEFAULT_BOTTOM_PANE_HEIGHT_PX);
    expect(readRightPaneDock()).toBe(DEFAULT_RIGHT_PANE_DOCK);
    expect(() => saveRightPanePreferredWidth(520)).not.toThrow();
    expect(() => saveRightPanePreferredHeight(280)).not.toThrow();
    expect(() => saveRightPaneDock("bottom")).not.toThrow();
  });
});
