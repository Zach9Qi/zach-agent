import { expect } from "@playwright/test";
import type { Locator, Page } from "@playwright/test";

export interface PageErrorTracker {
  pageErrors: string[];
  consoleErrors: string[];
}

/** 收集页面运行期的未捕获异常与控制台错误，防止界面已渲染但后台报错。 */
export function trackPageErrors(page: Page): PageErrorTracker {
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

export function expectNoRuntimeErrors(errors: PageErrorTracker): void {
  expect(errors.pageErrors).toEqual([]);
  expect(errors.consoleErrors).toEqual([]);
}

/** 等待页面上正在进行的 CSS 过渡动画结束（忽略被中途取消的 AbortError，不等待无限关键帧动画）。 */
export async function settleTransitions(page: Page): Promise<void> {
  await page.evaluate(() =>
    Promise.all(
      document
        .getAnimations()
        .filter((animation) => animation instanceof CSSTransition)
        .map((animation) => animation.finished.catch(() => undefined)),
    ),
  );
}

/** 打开自定义 Select 下拉并选择精确匹配的选项。 */
export async function selectCustomOption(
  page: Page,
  label: string,
  optionLabel: string,
): Promise<void> {
  await page.getByRole("combobox", { name: label }).click();
  await page.getByRole("listbox").getByRole("option", { name: optionLabel, exact: true }).click();
}

export function getSidebar(page: Page): Locator {
  return page.getByRole("navigation", { name: "侧栏" });
}

export function getTranscript(page: Page): Locator {
  return page.getByLabel("对话记录");
}

export function getComposer(page: Page): Locator {
  return page.getByLabel("输入消息");
}

/** 在输入舱填入消息并提交（默认按 Enter，可选点击发送按钮）。 */
export async function sendChatMessage(
  page: Page,
  content: string,
  options?: { viaButton?: boolean },
): Promise<void> {
  const composer = getComposer(page);
  await composer.fill(content);
  if (options?.viaButton) {
    await page.getByRole("button", { name: "发送" }).click();
  } else {
    await composer.press("Enter");
  }
}

export type SettingsTabName = "通用" | "模型广场" | "指令与技能" | "安全与权限" | "关于";

/** 从主工作台进入独立设置页并可选切换至指定 Tab。 */
export async function openSettingsTab(page: Page, tab?: SettingsTabName): Promise<void> {
  await page.getByRole("button", { name: "设置", exact: true }).click();
  if (tab && tab !== "通用") {
    await page.getByRole("tab", { name: tab }).click();
  }
}

/** 在设置页“通用”Tab 的主题外观单选组内切换外观。 */
export async function switchTheme(
  page: Page,
  themeLabel: "跟随系统" | "浅色" | "深色",
): Promise<void> {
  await page
    .getByRole("radiogroup", { name: "主题外观" })
    .getByRole("radio", { name: themeLabel })
    .click();
}

/** 在真实 Chromium 中把语义 CSS Token（如 `--danger`）解析为当前主题下的计算色值。 */
export async function resolveCssTokenColor(
  page: Page,
  tokenVar: string,
  property: "color" | "backgroundColor" = "color",
): Promise<string> {
  return page.evaluate(
    ({ name, prop }) => {
      const probe = document.createElement("span");
      probe.style.position = "fixed";
      probe.style.visibility = "hidden";
      probe.style[prop] = `var(${name})`;
      document.body.appendChild(probe);
      const resolved = window.getComputedStyle(probe)[prop];
      probe.remove();
      return resolved;
    },
    { name: tokenVar, prop: property },
  );
}
