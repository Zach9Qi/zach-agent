import type { Page, PageScreenshotOptions, TestInfo } from "@playwright/test";

export type ColorScheme = "light" | "dark";

/** 视觉、主题、像素与排版契约用例：日常 CI 与截图验收始终跑亮/暗双模式。 */
export const DUAL_SCHEMES: readonly ColorScheme[] = ["light", "dark"];

/**
 * 纯功能/状态机/滚动交互用例的配色判定：
 * 日常 PR CI 仅在 light 模式下执行，避免同套交互逻辑在双模式下重复跑两遍 Chromium；
 * 开启 `E2E_SCREENSHOTS=1`（视觉验收）或 `E2E_ALL_SCHEMES=1`（定时/手动全量 CI）时自动恢复亮/暗双模式全量执行。
 */
export function shouldRunFunctionalScheme(scheme: ColorScheme): boolean {
  return (
    scheme === "light" ||
    process.env.E2E_SCREENSHOTS === "1" ||
    process.env.E2E_ALL_SCHEMES === "1"
  );
}

/**
 * 亮/暗双模式视觉验收截图默认按需开启（`E2E_SCREENSHOTS=1`），
 * 避免日常 CI 双平台每次无条件落盘 50 张 PNG；
 * 用例失败时的故障截图仍由 playwright.config.ts 的 `screenshot: "only-on-failure"` 自动兜底。
 */
export async function saveAcceptanceScreenshot(
  page: Page,
  testInfo: TestInfo,
  fileName: string,
  options?: Omit<PageScreenshotOptions, "path">,
): Promise<void> {
  if (process.env.E2E_SCREENSHOTS !== "1") {
    return;
  }
  await page.screenshot({ ...options, path: testInfo.outputPath(fileName) });
}
