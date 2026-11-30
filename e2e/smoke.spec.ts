import { expect, test } from "@playwright/test";
import type { Page } from "@playwright/test";

import { installTauriMock, readInvokedCommands } from "./tauri-mock";

// 收集页面运行期的未捕获异常与控制台错误，防止界面“看起来渲染了但后台报错”。
function trackPageErrors(page: Page) {
  const pageErrors: string[] = [];
  const consoleErrors: string[] = [];

  page.on("pageerror", (error) => {
    pageErrors.push(error.message);
  });
  page.on("console", (message) => {
    if (message.type() === "error") {
      consoleErrors.push(message.text());
    }
  });

  return { pageErrors, consoleErrors };
}

test.describe("桌面前端冒烟路径", () => {
  test.use({ colorScheme: "light" });

  test("打开首页 5 秒内渲染应用骨架与版本号，且样式正确挂载", async ({ page }) => {
    const errors = trackPageErrors(page);
    await installTauriMock(page, {
      app_info: {
        ok: true,
        value: { coreName: "agent-core", coreVersion: "0.1.0", shellVersion: "0.2.0" },
      },
    });

    await page.goto("/");

    const banner = page.getByRole("banner");
    const main = page.getByRole("main");
    const heading = page.getByRole("heading", { level: 1, name: "zach-agent" });

    await expect(banner).toBeVisible({ timeout: 5_000 });
    await expect(page.getByRole("button", { name: "最小化" })).toBeVisible({ timeout: 5_000 });
    await expect(page.getByRole("button", { name: "最大化" })).toBeVisible({ timeout: 5_000 });
    await expect(page.getByRole("button", { name: "关闭" })).toBeVisible({ timeout: 5_000 });

    await expect(main).toBeVisible({ timeout: 5_000 });
    await expect(heading).toBeVisible({ timeout: 5_000 });

    await expect(page.getByText("agent-core 0.1.0")).toBeVisible({ timeout: 5_000 });
    await expect(page.getByText("桌面壳 0.2.0")).toBeVisible({ timeout: 5_000 });
    await expect(page.getByRole("alert")).toHaveCount(0);
    await expect(page.getByRole("status")).toHaveCount(0);

    // 验证 Tailwind CSS 与语义变量已真实挂载，拦住样式丢失或无样式白屏。
    const rootShell = page.locator("#root > div");
    const styles = await rootShell.evaluate((el) => {
      const computed = window.getComputedStyle(el);
      return {
        display: computed.display,
        flexDirection: computed.flexDirection,
        backgroundColor: computed.backgroundColor,
        color: computed.color,
        height: el.getBoundingClientRect().height,
        viewportHeight: window.innerHeight,
      };
    });
    expect(styles.display).toBe("flex");
    expect(styles.flexDirection).toBe("column");
    expect(styles.backgroundColor).toBe("rgb(245, 245, 247)");
    expect(styles.color).toBe("rgb(29, 29, 31)");
    expect(Math.abs(styles.height - styles.viewportHeight)).toBeLessThanOrEqual(1);

    const bannerBox = await banner.boundingBox();
    const mainBox = await main.boundingBox();
    expect(bannerBox).not.toBeNull();
    expect(mainBox).not.toBeNull();
    if (bannerBox && mainBox) {
      expect(bannerBox.width).toBeGreaterThan(0);
      expect(bannerBox.height).toBeGreaterThan(0);
      expect(mainBox.width).toBeGreaterThan(0);
      expect(mainBox.height).toBeGreaterThan(0);
      expect(mainBox.y).toBeGreaterThanOrEqual(bannerBox.y + bannerBox.height - 1);
    }

    const headingFontSize = await heading.evaluate((el) =>
      Number.parseFloat(window.getComputedStyle(el).fontSize),
    );
    expect(headingFontSize).toBeGreaterThanOrEqual(24);

    expect(await readInvokedCommands(page)).toContain("app_info");
    expect(errors.pageErrors).toEqual([]);
    expect(errors.consoleErrors).toEqual([]);
  });

  test("app_info 返回错误时展示可识别错误提示且页面不崩溃", async ({ page }) => {
    const errors = trackPageErrors(page);
    await installTauriMock(page, {
      app_info: {
        ok: false,
        error: "command app_info not allowed",
      },
    });

    await page.goto("/");

    await expect(page.getByRole("banner")).toBeVisible({ timeout: 5_000 });
    await expect(page.getByRole("heading", { level: 1, name: "zach-agent" })).toBeVisible({
      timeout: 5_000,
    });

    const alert = page.getByRole("alert");
    await expect(alert).toBeVisible({ timeout: 5_000 });
    await expect(alert).toContainText("无法读取版本信息");
    await expect(alert).toContainText("command app_info not allowed");
    await expect(page.getByText("桌面壳")).toHaveCount(0);
    await expect(page.getByRole("status")).toHaveCount(0);

    const alertBg = await alert.evaluate((el) => window.getComputedStyle(el).backgroundColor);
    expect(alertBg).not.toBe("rgba(0, 0, 0, 0)");

    expect(await readInvokedCommands(page)).toContain("app_info");
    expect(errors.pageErrors).toEqual([]);
    expect(errors.consoleErrors).toEqual([]);
  });

  test("缺少 Tauri 运行时时仍展示错误提示且无未捕获异常", async ({ page }) => {
    const errors = trackPageErrors(page);

    await page.goto("/");

    await expect(page.getByRole("banner")).toBeVisible({ timeout: 5_000 });
    const alert = page.getByRole("alert");
    await expect(alert).toBeVisible({ timeout: 5_000 });
    await expect(alert).toContainText("无法读取版本信息");
    await expect(page.getByRole("status")).toHaveCount(0);

    expect(errors.pageErrors).toEqual([]);
    expect(errors.consoleErrors).toEqual([]);
  });
});
