import { expect } from "@playwright/test";
import type { Locator, Page } from "@playwright/test";

export interface ChatLayoutMetrics {
  gapBelowComposer: number;
  horizontalOverflow: number;
}

// 测量主画布滚动容器与底部悬浮输入舱的几何关系，防止类似 T-040→T-042（收折步骤 sr-only
// 越过裁剪层撑出 255px 空白）或窄屏横向溢出静默回归。
export async function measureChatLayout(page: Page): Promise<ChatLayoutMetrics> {
  return page.evaluate(() => {
    const main = document.querySelector("main");
    const scroller = main?.parentElement;
    const form = main?.querySelector("form");
    if (!scroller || !form) {
      throw new Error("缺少主画布滚动容器或输入舱表单");
    }
    const metricsBar = main?.querySelector("[data-session-metrics]");
    const bottomAnchor = metricsBar ?? form;
    const scrollerRect = scroller.getBoundingClientRect();
    const anchorRect = bottomAnchor.getBoundingClientRect();
    return {
      gapBelowComposer: scrollerRect.bottom - anchorRect.bottom,
      horizontalOverflow: scroller.scrollWidth - scroller.clientWidth,
    };
  });
}

export async function assertChatLayoutInvariants(
  page: Page,
  options?: { maxComposerBottomGapPx?: number },
): Promise<ChatLayoutMetrics> {
  const maxGap = options?.maxComposerBottomGapPx ?? 20;
  const metrics = await measureChatLayout(page);
  expect(metrics.gapBelowComposer).toBeGreaterThanOrEqual(0);
  expect(metrics.gapBelowComposer).toBeLessThanOrEqual(maxGap);
  expect(metrics.horizontalOverflow).toBeLessThanOrEqual(1);
  return metrics;
}

// 与 harness/eslint/design-guard.js 的 NON_TEXT_INPUT_TYPES 保持同一份清单。
const NON_TEXT_INPUT_TYPES = ["checkbox", "radio", "range", "hidden", "submit", "reset", "button", "image"];

export interface SettingsControlMetrics {
  fieldWidths: number[];
  fieldHeights: number[];
  fieldRights: number[];
  segmentedHeights: number[];
  untiered: string[];
}

// 设置行控件宽度与高度阶梯（docs/design/patterns.md 第 7 节“行内控件宽度与高度”）：
// 同一作用域内所有 field 档控件（TextField、Select、FieldCluster）等宽（240px）、同高（32px）且右缘对齐；
// 行内默认 md 档 SegmentedControl 同样保持 32px 高度，防止高矮参差与按选项文字缩窄静默回归。
export async function measureSettingsControls(scope: Locator): Promise<SettingsControlMetrics> {
  return scope.evaluate((root, nonTextTypes) => {
    const inputSelector = `[data-settings-row] input${nonTextTypes.map((t) => `:not([type="${t}"])`).join("")}`;
    const visible = (el: Element) => {
      const rect = el.getBoundingClientRect();
      return rect.width > 0 && rect.height > 0;
    };
    const fields = [...root.querySelectorAll('[data-settings-row] [data-control-width="field"]')].filter(visible);
    const segmented = [
      ...root.querySelectorAll('[data-settings-row] [role="radiogroup"][data-control-size="md"]'),
    ].filter(visible);
    const untiered = [
      ...root.querySelectorAll(
        `[data-settings-row] [role="combobox"], ${inputSelector}, [data-settings-row] textarea`,
      ),
    ]
      .filter(visible)
      .filter((el) => !el.hasAttribute("data-control-width"))
      .map((el) => el.outerHTML.slice(0, 120));
    return {
      fieldWidths: fields.map((el) => el.getBoundingClientRect().width),
      fieldHeights: fields.map((el) => el.getBoundingClientRect().height),
      fieldRights: fields.map((el) => el.getBoundingClientRect().right),
      segmentedHeights: segmented.map((el) => el.getBoundingClientRect().height),
      untiered,
    };
  }, NON_TEXT_INPUT_TYPES);
}

export async function assertSettingsControlWidths(
  scope: Locator,
  options?: { minFields?: number; fieldWidthPx?: number; controlHeightPx?: number },
): Promise<SettingsControlMetrics> {
  const expectedWidth = options?.fieldWidthPx ?? 240;
  const expectedHeight = options?.controlHeightPx ?? 32;
  const metrics = await measureSettingsControls(scope);
  expect(metrics.untiered).toEqual([]);
  expect(metrics.fieldWidths.length).toBeGreaterThanOrEqual(options?.minFields ?? 1);
  for (const width of metrics.fieldWidths) {
    expect(Math.abs(width - expectedWidth)).toBeLessThanOrEqual(1);
  }
  for (const height of [...metrics.fieldHeights, ...metrics.segmentedHeights]) {
    expect(Math.abs(height - expectedHeight)).toBeLessThanOrEqual(1);
  }
  const rights = metrics.fieldRights;
  if (rights.length > 0) {
    expect(Math.max(...rights) - Math.min(...rights)).toBeLessThanOrEqual(1);
  }
  return metrics;
}

export async function assertSidebarWidth(nav: Locator, expectedWidthPx = 248): Promise<number> {
  const box = await nav.boundingBox();
  expect(box).not.toBeNull();
  const width = box?.width ?? 0;
  expect(Math.abs(width - expectedWidthPx)).toBeLessThanOrEqual(1);
  return width;
}
