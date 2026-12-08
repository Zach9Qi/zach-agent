import type { Page, PageScreenshotOptions, TestInfo } from "@playwright/test";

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
