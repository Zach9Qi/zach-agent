import { expect } from "@playwright/test";
import type { Page } from "@playwright/test";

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
    const scrollerRect = scroller.getBoundingClientRect();
    const formRect = form.getBoundingClientRect();
    return {
      gapBelowComposer: scrollerRect.bottom - formRect.bottom,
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
