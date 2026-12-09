import { expect, test } from "@playwright/test";
import type { Page } from "@playwright/test";

import {
  assertChatLayoutInvariants,
  assertSettingsControlWidths,
  assertSidebarWidth,
} from "./layout-invariants";
import { installTauriMock, readInvokedCalls, readInvokedCommands } from "./tauri-mock";
import { saveAcceptanceScreenshot } from "./screenshot";

async function settle(page: Page): Promise<void> {
  await page.evaluate(() =>
    Promise.all(
      document
        .getAnimations()
        .filter((animation) => animation instanceof CSSTransition)
        .map((animation) => animation.finished.catch(() => undefined)),
    ),
  );
}

function trackPageErrors(page: Page) {
  const pageErrors: string[] = [];
  const consoleErrors: string[] = [];
  page.on("pageerror", (error) => pageErrors.push(error.message));
  page.on("console", (message) => {
    if (message.type() === "error") consoleErrors.push(message.text());
  });
  return { pageErrors, consoleErrors };
}

async function selectCustomOption(page: Page, label: string, optionLabel: string): Promise<void> {
  await page.getByRole("combobox", { name: label }).click();
  await page.getByRole("listbox").getByRole("option", { name: optionLabel, exact: true }).click();
}

for (const scheme of ["light", "dark"] as const) {
  test.describe(`T-024/T-028 独立多 Tab 设置页、自定义 Select、多协议配置与安全策略（${scheme}）`, () => {
    test.use({ colorScheme: scheme });

    test("同协议多配置管理、/v1/models 同步保留自定义模型、安全策略持久化、设置搜索与 ModelSwitcher 浮层切换", async ({
      page,
    }, testInfo) => {
      const errors = trackPageErrors(page);

      await installTauriMock(page, {
        platform: "windows",
        runtimeStatus: {
          platform: "windows",
          activeProfileId: "ant-main",
          activeModel: "claude-sonnet-4-5",
          maxSteps: null,
          profiles: [
            {
              id: "ant-main",
              name: "Anthropic 官方",
              preset: "anthropic",
              protocol: "anthropic_messages",
              baseUrl: "https://api.anthropic.com",
              maxOutputTokens: null,
              syncedModels: [
                "claude-sonnet-4-5",
                "claude-3-7-sonnet",
                "claude-opus-4-1",
                "claude-haiku-3-5",
                "claude-3-5-sonnet-20241022",
                "claude-3-5-haiku-20241022",
                "claude-3-opus-20240229",
                "claude-3-sonnet-20240229",
                "claude-3-haiku-20240307",
                "claude-sonnet-4-0",
              ],
              customModels: ["claude-custom-lab"],
              supportsModelListing: true,
              apiKeyConfigured: true,
            },
            {
              id: "ant-relay",
              name: "Anthropic 企业中转",
              preset: "custom",
              protocol: "anthropic_messages",
              baseUrl: "https://relay.anthropic.example.com",
              custom: {
                protocol: "anthropic_messages",
                baseUrl: "https://relay.anthropic.example.com",
                authMode: "bearer",
              },
              maxOutputTokens: 8192,
              syncedModels: ["claude-sonnet-4-5"],
              customModels: [],
              supportsModelListing: true,
              apiKeyConfigured: false,
            },
            {
              id: "openai-chat-gw",
              name: "OpenAI Chat 网关",
              preset: "custom",
              protocol: "openai_chat_completions",
              baseUrl: "https://chat-gw.example.com",
              custom: {
                protocol: "openai_chat_completions",
                baseUrl: "https://chat-gw.example.com",
                includeUsage: true,
              },
              maxOutputTokens: null,
              syncedModels: ["deepseek-chat", "qwen-max"],
              customModels: [],
              supportsModelListing: true,
              apiKeyConfigured: true,
            },
            {
              id: "openai-resp-main",
              name: "OpenAI Responses",
              preset: "openai",
              protocol: "openai_responses",
              baseUrl: "https://api.openai.com",
              maxOutputTokens: null,
              syncedModels: ["gpt-5"],
              customModels: ["o4-mini"],
              supportsModelListing: true,
              apiKeyConfigured: true,
            },
          ],
        },
        syncModelsResponse: ["claude-sonnet-4-5", "claude-opus-4-1", "claude-haiku-3-5"],
        testModelResponses: [
          { latencyMs: 186 },
          {
            code: "PROVIDER_ERROR",
            message: "上游模型返回 404 模型不存在",
            retryable: false,
          },
          { latencyMs: 142 },
        ],
      });

      await page.goto("/");
      // 主侧栏宽度固定 248px，切入设置后设置导航侧栏保持等宽零跳动。
      await assertSidebarWidth(page.getByRole("navigation", { name: "侧栏" }), 248);

      // 1. 输入舱左下角 ModelSwitcher 固定高度左右分栏浮层：顶部全局搜索、左侧置顶收藏/最近使用与服务商搜索、右侧局部模型搜索。
      const switcherTrigger = page.getByRole("button", { name: "模型配置：claude-sonnet-4-5" });
      await expect(switcherTrigger).toBeVisible();
      await switcherTrigger.click();

      const switcherDialog = page.getByRole("dialog", { name: "切换模型" });
      await expect(switcherDialog).toBeVisible();
      const switcherNav = switcherDialog.getByRole("navigation", { name: "模型分类与服务商" });
      await expect(switcherNav).toContainText("Anthropic 官方");
      await expect(switcherNav).toContainText("Anthropic 企业中转");
      await expect(switcherNav).toContainText("OpenAI Chat 网关");
      await expect(switcherNav).toContainText("OpenAI Responses");
      await expect(switcherNav).not.toContainText("OpenAI Chat 网关 · OpenAI Chat");
      await expect(
        switcherNav.getByRole("button", { name: /Anthropic 官方/ }),
      ).toHaveAttribute("aria-pressed", "true");
      await expect(
        switcherNav.getByRole("button", { name: /OpenAI Chat 网关/ }),
      ).toHaveAttribute("aria-pressed", "false");
      // 切换到未配密钥的服务商核验右侧头部展示未配密钥，再切回 Anthropic 官方继续测试。
      await switcherNav.getByRole("button", { name: /Anthropic 企业中转/ }).click();
      await expect(switcherDialog.getByText("未配密钥")).toBeVisible();
      await switcherNav.getByRole("button", { name: /Anthropic 官方/ }).click();

      // 校验置顶顺序（收藏位于最近使用上方）与初始外框高度基线。
      const favTabBtn = switcherNav.getByRole("button", { name: /^收藏/ });
      const recentTabBtn = switcherNav.getByRole("button", { name: /^最近使用/ });
      const favTabBox = await favTabBtn.boundingBox();
      const recentTabBox = await recentTabBtn.boundingBox();
      expect(favTabBox && recentTabBox && favTabBox.y < recentTabBox.y).toBe(true);
      const initialBox = await switcherDialog.boundingBox();
      expect(initialBox).not.toBeNull();
      // 去掉底部独立「前往模型广场」行（移入标题行右侧轻图标按钮）后，浮层上限收敛至 380px。
      expect(initialBox?.height ?? 999).toBeLessThanOrEqual(382);
      const plazaBtnBox = await switcherDialog
        .getByRole("button", { name: "前往模型广场" })
        .boundingBox();
      const closeBtnBox = await switcherDialog
        .getByRole("button", { name: "关闭模型切换面板" })
        .boundingBox();
      expect(plazaBtnBox && closeBtnBox).toBeTruthy();
      if (plazaBtnBox && closeBtnBox) {
        expect(Math.abs(plazaBtnBox.y - closeBtnBox.y)).toBeLessThanOrEqual(2);
        expect(plazaBtnBox.x).toBeLessThan(closeBtnBox.x);
      }

      // 校验模型名称采用无衬线字体（不再是等宽字体）以与整体桌面风格和谐统一。
      const modelFontFamily = await switcherDialog
        .getByRole("button", { name: "claude-sonnet-4-5", exact: true })
        .evaluate((el) => window.getComputedStyle(el).fontFamily.toLowerCase());
      expect(modelFontFamily).not.toMatch(/mono|consolas|menlo|cascadia/);

      // 1b. 收藏模型、开启全局「思考」开关并选“高”，校验无逐模型思考按钮、高度零抖动且触发按钮更新。
      await expect(switcherDialog.getByRole("button", { name: /设置 .* 推理强度/ })).toHaveCount(0);
      await switcherDialog.getByRole("button", { name: "收藏 claude-sonnet-4-5" }).click();
      const thinkingSwitch = switcherDialog.getByRole("switch", { name: "思考" });
      await expect(thinkingSwitch).toHaveAttribute("aria-checked", "false");
      await expect(switcherDialog.getByRole("radiogroup", { name: "思考强度" })).toHaveCount(0);
      await thinkingSwitch.click();
      const effortGroup = switcherDialog.getByRole("radiogroup", { name: "思考强度" });
      await expect(effortGroup).toBeVisible();
      await expect(effortGroup.getByRole("radio", { name: "关闭", exact: true })).toHaveCount(0);
      await expect(effortGroup.getByRole("radio", { name: "最低", exact: true })).toHaveCount(0);
      await effortGroup.getByRole("radio", { name: "高", exact: true }).click();
      await expect(switcherDialog).toBeVisible();
      await expect(effortGroup.getByRole("radio", { name: "高", exact: true })).toHaveAttribute(
        "aria-checked",
        "true",
      );
      await expect(
        page.getByRole("button", { name: "模型配置：claude-sonnet-4-5 · 高" }),
      ).toBeVisible();
      const afterEffortBox = await switcherDialog.boundingBox();
      expect(Math.abs((afterEffortBox?.height ?? 0) - (initialBox?.height ?? 0))).toBeLessThanOrEqual(1);
      await settle(page);
      await saveAcceptanceScreenshot(page, testInfo, `t063-model-switcher-${scheme}.png`);

      // 1c. 验证左侧服务商独立搜索、右侧局部模型搜索、置顶收藏标签（单行紧凑行高）与全局搜索均保持固定高度零抖动。
      const providerSearch = switcherDialog.getByRole("searchbox", { name: "搜索服务商" });
      await providerSearch.fill("OpenAI");
      await expect(switcherNav.getByRole("button", { name: /OpenAI Chat 网关/ })).toBeVisible();
      await expect(switcherNav.getByRole("button", { name: /Anthropic 官方/ })).toHaveCount(0);
      const afterProviderFilterBox = await switcherDialog.boundingBox();
      expect(
        Math.abs((afterProviderFilterBox?.height ?? 0) - (initialBox?.height ?? 0)),
      ).toBeLessThanOrEqual(1);
      await providerSearch.fill("");

      const localSearch = switcherDialog.getByRole("searchbox", { name: "搜索当前列表模型" });
      await localSearch.fill("custom-lab");
      await expect(
        switcherDialog.getByRole("button", { name: "claude-custom-lab", exact: true }),
      ).toBeVisible();
      const afterLocalFilterBox = await switcherDialog.boundingBox();
      expect(
        Math.abs((afterLocalFilterBox?.height ?? 0) - (initialBox?.height ?? 0)),
      ).toBeLessThanOrEqual(1);
      await localSearch.fill("");

      await favTabBtn.click();
      const favRowBtn = switcherDialog.getByRole("button", {
        name: /claude-sonnet-4-5.*Anthropic 官方/,
      });
      await expect(favRowBtn).toBeVisible();
      const favRowBox = await favRowBtn.boundingBox();
      expect(favRowBox?.height ?? 99).toBeLessThanOrEqual(32);
      const afterFavTabBox = await switcherDialog.boundingBox();
      expect(Math.abs((afterFavTabBox?.height ?? 0) - (initialBox?.height ?? 0))).toBeLessThanOrEqual(1);

      const globalSearch = switcherDialog.getByRole("searchbox", { name: "全局搜索所有模型" });
      await globalSearch.fill("no-such-model");
      const emptyGlobalBox = await switcherDialog.boundingBox();
      expect(Math.abs((emptyGlobalBox?.height ?? 0) - (initialBox?.height ?? 0))).toBeLessThanOrEqual(1);

      await globalSearch.fill("deepseek");
      await expect(switcherDialog.getByText("全局搜索结果")).toBeVisible();
      await switcherDialog.getByRole("button", { name: "deepseek-chat", exact: true }).click();
      await expect(switcherDialog).toBeHidden();
      // 跨协议切换模型后全局思考档位保持“高”，且仅选择模型不会写入“最近使用”。
      await expect(
        page.getByRole("button", { name: "模型配置：deepseek-chat · 高" }),
      ).toBeVisible();

      await page.getByRole("button", { name: "模型配置：deepseek-chat · 高" }).click();
      const switcherBeforeSend = page.getByRole("dialog", { name: "切换模型" });
      await expect(
        switcherBeforeSend
          .getByRole("navigation", { name: "模型分类与服务商" })
          .getByRole("button", { name: /^最近使用.*0个/ }),
      ).toBeVisible();
      await page.keyboard.press("Escape");

      // 1d. 实际发送一条消息后，重开浮层核验“最近使用”已记录 deepseek-chat，且单行紧凑渲染。
      const chatInput = page.getByLabel("输入消息");
      await chatInput.fill("测试最近使用模型记录");
      await chatInput.press("Enter");
      await expect(page.getByText("已收到：测试最近使用模型记录")).toBeVisible();

      await page.getByRole("button", { name: "模型配置：deepseek-chat · 高" }).click();
      const reopenedSwitcher = page.getByRole("dialog", { name: "切换模型" });
      await reopenedSwitcher
        .getByRole("navigation", { name: "模型分类与服务商" })
        .getByRole("button", { name: /^最近使用.*1个/ })
        .click();
      const recentRowBtn = reopenedSwitcher.getByRole("button", {
        name: /deepseek-chat.*OpenAI Chat 网关/,
      });
      await expect(recentRowBtn).toBeVisible();
      const recentRowBox = await recentRowBtn.boundingBox();
      expect(recentRowBox?.height ?? 99).toBeLessThanOrEqual(32);
      await reopenedSwitcher.getByRole("button", { name: "前往模型广场" }).click();
      await expect(page.getByRole("navigation", { name: "侧栏" })).toHaveCount(0);
      const settingsNav = page.getByRole("navigation", { name: "设置导航" });
      await expect(settingsNav).toBeVisible();
      await assertSidebarWidth(settingsNav, 248);
      await expect(page.getByRole("heading", { level: 1, name: "模型广场" })).toBeVisible();

      // 服务商卡片紧凑单层无展开按钮，在 760px 宽幅设置列下横向双列排布；独立「模型测试」区支持按服务商筛选、搜索、多选批量测试与单处报错。
      const antCard = page.getByRole("article", { name: "Anthropic 官方" });
      const relayCard = page.getByRole("article", { name: "Anthropic 企业中转" });
      await expect(antCard).toBeVisible();
      await expect(relayCard).toBeVisible();
      await expect(antCard.getByRole("button", { name: /展开|收起/ })).toHaveCount(0);
      const antCardBox = await antCard.boundingBox();
      const relayCardBox = await relayCard.boundingBox();
      expect(antCardBox && relayCardBox).toBeTruthy();
      if (antCardBox && relayCardBox) {
        expect(relayCardBox.x).toBeGreaterThan(antCardBox.x + 100);
        expect(Math.abs(relayCardBox.y - antCardBox.y)).toBeLessThanOrEqual(2);
      }

      const quickAddHeading = page.getByRole("heading", { level: 2, name: "快速添加" });
      const testRegion = page.getByRole("region", { name: "模型测试" });
      await expect(quickAddHeading).toBeVisible();
      await expect(testRegion).toBeVisible();
      // 模型测试区位于快速添加下方（页面最底部）。
      const quickAddBox = await quickAddHeading.boundingBox();
      const testRegionBox = await testRegion.boundingBox();
      expect(quickAddBox && testRegionBox && testRegionBox.y > quickAddBox.y).toBe(true);

      // 全部视图下跨服务商同名模型在同一行以服务商微标签清晰区分。
      const dupProviderTags = testRegion.locator('[data-duplicate-model="true"]');
      await expect(dupProviderTags).toHaveCount(2);
      await expect(dupProviderTags.nth(0)).toHaveText("Anthropic 官方");
      await expect(dupProviderTags.nth(1)).toHaveText("Anthropic 企业中转");
      await testRegion.scrollIntoViewIfNeeded();
      await settle(page);
      await saveAcceptanceScreenshot(page, testInfo, `t063-model-plaza-all-${scheme}.png`);

      const testModelList = testRegion.getByRole("list", { name: "待测模型列表" });
      const scrollMetrics = await testModelList.evaluate((el) => ({
        clientHeight: el.clientHeight,
        scrollHeight: el.scrollHeight,
      }));
      expect(scrollMetrics.clientHeight).toBeLessThanOrEqual(302);
      expect(scrollMetrics.scrollHeight).toBeGreaterThan(scrollMetrics.clientHeight);

      // 切换到 Anthropic 官方筛选，验证行内仍常显服务商标识，勾选两个模型批量测试（1 连通 + 1 失败），验证单处报错且无重复“连接失败”。
      const filterGroup = testRegion.getByRole("group", { name: "按服务商筛选待测模型" });
      await filterGroup.getByRole("button", { name: /Anthropic 官方/ }).click();
      await expect(testRegion.locator('[data-provider-tag="ant-main"]').first()).toBeVisible();
      await testRegion.getByRole("checkbox", { name: "选择 Anthropic 官方 的 claude-sonnet-4-5" }).click();
      await testRegion.getByRole("checkbox", { name: "选择 Anthropic 官方 的 claude-3-7-sonnet" }).click();
      await testRegion.getByRole("button", { name: "批量测试 (2)" }).click();
      await expect(testRegion.getByText("已连通 · 186ms")).toBeVisible();
      await expect(testRegion.getByRole("alert")).toHaveCount(1);
      await expect(testRegion.getByRole("alert")).toContainText("上游模型返回 404 模型不存在");
      await expect(testRegion.getByText("连接失败")).toHaveCount(0);
      await settle(page);
      await saveAcceptanceScreenshot(page, testInfo, `t063-model-plaza-${scheme}.png`);

      const testSearch = testRegion.getByRole("searchbox", { name: "搜索待测模型" });
      await testSearch.fill("custom-lab");
      await expect(testRegion.getByText("1 / 16")).toBeVisible();
      await expect(testModelList.getByText("claude-custom-lab")).toBeVisible();
      await expect(testModelList.getByText("claude-sonnet-4-5")).toHaveCount(0);
      await testSearch.fill("");

      // 2b. 切到“通用”Tab 验证外观微型预览选择卡与单轮步数上限（不限开启时收起数值输入，关闭后保存 1..=1000，全页零原生 <select>）。
      await expect(page.locator("select")).toHaveCount(0);
      await page.getByRole("tab", { name: "通用" }).click();
      await expect(page.getByRole("heading", { level: 1, name: "通用" })).toBeVisible();
      const themeGroup = page.getByRole("radiogroup", { name: "主题外观" });
      await expect(themeGroup.getByRole("radio", { name: "浅色" })).toBeVisible();
      await expect(themeGroup.getByRole("radio", { name: "深色" })).toBeVisible();
      await expect(themeGroup.getByRole("radio", { name: "跟随系统" })).toBeVisible();
      // 校验局部主题预览缩略图在亮/暗宿主主题下都真实渲染出对应的亮/暗画布底色。
      const previewBgs = await themeGroup.evaluate((el) => {
        const lightSurface = el.querySelector('[data-theme-preview="light"]');
        const darkSurface = el.querySelector('[data-theme-preview="dark"]');
        return {
          light: lightSurface ? window.getComputedStyle(lightSurface).backgroundColor : null,
          dark: darkSurface ? window.getComputedStyle(darkSurface).backgroundColor : null,
        };
      });
      expect(previewBgs).toEqual({
        light: "rgb(250, 251, 253)",
        dark: "rgb(22, 25, 32)",
      });

      const unlimitedSwitch = page.getByRole("switch", { name: "不限" });
      await expect(unlimitedSwitch).toHaveAttribute("aria-checked", "true");
      await expect(page.getByLabel("单轮步数上限")).toHaveCount(0);
      await unlimitedSwitch.click();
      const stepsInput = page.getByLabel("单轮步数上限");
      await expect(stepsInput).toBeEnabled();
      await stepsInput.fill("30");
      await page.getByRole("button", { name: "保存", exact: true }).click();
      await expect(page.getByText("已保存为 30 步")).toBeVisible();
      await settle(page);
      // 通用页只有 compact 档步数输入，不要求 field 档数量，但行内输入框必须挂宽度档位。
      await assertSettingsControlWidths(page.getByRole("main"), { minFields: 0 });
      await saveAcceptanceScreenshot(page, testInfo, `t062-settings-general-${scheme}.png`);
      await unlimitedSwitch.click();
      await expect(unlimitedSwitch).toHaveAttribute("aria-checked", "true");
      await expect(page.getByLabel("单轮步数上限")).toHaveCount(0);

      // 3. 切回“模型广场”Tab 打开第一个服务商编辑弹窗：验证保存前连通测试、高级折叠、最大输出 Token、同步保留自定义模型、筛选与保存关闭。
      await page.getByRole("tab", { name: "模型广场" }).click();
      await page.getByRole("button", { name: "编辑 Anthropic 官方" }).click();
      const profileDialog = page.getByRole("dialog", { name: "编辑服务商：Anthropic 官方" });
      await expect(profileDialog).toBeVisible();
      const advancedBtn = profileDialog.getByRole("button", { name: /高级选项/ });
      await expect(advancedBtn).toHaveAttribute("aria-expanded", "false");
      await advancedBtn.click();
      await expect(advancedBtn).toHaveAttribute("aria-expanded", "true");
      await expect(profileDialog.getByLabel("最大输出 Token")).toHaveValue("");
      await profileDialog.getByLabel("最大输出 Token").fill("16384");
      await profileDialog.getByRole("button", { name: "同步模型" }).click();
      const modelList = profileDialog.getByRole("list", { name: "模型列表" });
      await expect(modelList.getByText("claude-opus-4-1")).toBeVisible();
      await expect(modelList.getByText("claude-custom-lab")).toBeVisible();
      await profileDialog.getByRole("button", { name: "测试模型 claude-opus-4-1 连通性" }).click();
      await expect(profileDialog.getByText("已连通 · 142ms")).toBeVisible();

      const filterInput = profileDialog.getByLabel("筛选可用模型");
      await filterInput.fill("opus");
      await expect(modelList.getByText("claude-opus-4-1")).toBeVisible();
      await expect(modelList.getByText("claude-custom-lab")).toHaveCount(0);
      await filterInput.fill("");
      await settle(page);
      // 名称、密钥、手动添加模型、最大输出 Token 同宽且右缘对齐。
      await assertSettingsControlWidths(profileDialog, { minFields: 4 });
      await saveAcceptanceScreenshot(page, testInfo, `t063-model-plaza-dialog-${scheme}.png`);

      await profileDialog.getByRole("button", { name: "保存配置" }).click();
      await expect(profileDialog).toHaveCount(0);
      await expect(page.getByText("配置已保存")).toBeVisible();

      // 3b. 删除服务商弹出二次确认框（默认焦点落“取消”），先取消核验不删除，再确认删除。
      await page.getByRole("button", { name: "删除 Anthropic 企业中转" }).click();
      const deleteDialog = page.getByRole("dialog", { name: "删除服务商" });
      await expect(deleteDialog).toBeVisible();
      await expect(deleteDialog.getByRole("button", { name: "取消" })).toBeFocused();
      await settle(page);
      await saveAcceptanceScreenshot(page, testInfo, `t029-settings-delete-confirm-${scheme}.png`);
      await deleteDialog.getByRole("button", { name: "取消" }).click();
      await expect(deleteDialog).toHaveCount(0);
      await expect(page.getByRole("article", { name: "Anthropic 企业中转" })).toBeVisible();

      await page.getByRole("button", { name: "删除 Anthropic 企业中转" }).click();
      await page.getByRole("dialog", { name: "删除服务商" }).getByRole("button", { name: "确认删除" }).click();
      await expect(page.getByRole("dialog", { name: "删除服务商" })).toHaveCount(0);
      await expect(page.getByText("已删除服务商并清除密钥")).toBeVisible();

      // 4. 切到“安全与权限”Tab：验证折叠高危基线、五工具分段器即时保存、弹窗新增规则与紧凑禁用路径 Tag 流（无底部常驻保存按钮）。
      await page.getByRole("tab", { name: "安全与权限" }).click();
      await expect(page.getByRole("heading", { level: 1, name: "安全与权限" })).toBeVisible();
      await expect(page.getByRole("button", { name: "保存安全策略" })).toHaveCount(0);
      const baselineToggle = page.getByRole("button", { name: /高危终端命令拦截/ });
      await expect(baselineToggle).toHaveAttribute("aria-expanded", "false");
      await expect(baselineToggle).toHaveCSS("cursor", "pointer");
      await expect(baselineToggle).toContainText("始终开启");
      await baselineToggle.click();
      await expect(baselineToggle).toHaveAttribute("aria-expanded", "true");

      const writeAskRadio = page
        .getByRole("radiogroup", { name: "写入文件" })
        .getByRole("radio", { name: "询问" });
      await expect(writeAskRadio).toHaveCSS("cursor", "pointer");
      await writeAskRadio.click();
      await expect
        .poll(
          async () =>
            (await readInvokedCalls(page)).filter((c) => c.cmd === "save_security_policy").length,
        )
        .toBeGreaterThanOrEqual(1);
      await expect(page.getByText("已保存", { exact: true })).toHaveCount(0);
      await page
        .getByRole("radiogroup", { name: "编辑文件" })
        .getByRole("radio", { name: "拒绝" })
        .click();

      await page.getByRole("button", { name: "添加规则" }).click();
      const ruleDialog = page.getByRole("dialog", { name: "添加自定义规则" });
      await expect(ruleDialog).toBeVisible();
      await ruleDialog
        .getByRole("radiogroup", { name: "策略动作" })
        .getByRole("radio", { name: "允许" })
        .click();
      // 弹窗内展开 Select 后按 Escape 应只关 Select，不关闭规则对话框。
      await ruleDialog.getByRole("combobox", { name: "目标工具" }).click();
      await expect(page.getByRole("listbox")).toBeVisible();
      await page.keyboard.press("Escape");
      await expect(page.getByRole("listbox")).toHaveCount(0);
      await expect(ruleDialog).toBeVisible();
      await selectCustomOption(page, "目标工具", "终端命令");

      await ruleDialog.getByLabel("命令模式").fill("git status*");
      await ruleDialog.getByLabel("原因说明").fill("允许只读 git status");
      await settle(page);
      // 规则名称、目标工具 Select、路径/命令模式、原因说明同宽且右缘对齐。
      await assertSettingsControlWidths(ruleDialog, { minFields: 5 });
      await saveAcceptanceScreenshot(page, testInfo, `t062-settings-rule-dialog-${scheme}.png`);

      await ruleDialog.getByRole("button", { name: "保存规则" }).click();
      await expect(ruleDialog).toHaveCount(0);
      await page.getByLabel("新增禁止访问路径").fill("**/*.secret");
      await page.getByRole("button", { name: "添加", exact: true }).click();
      await expect(page.getByRole("list", { name: "禁止访问路径列表" })).toContainText(
        "**/*.secret",
      );
      await expect
        .poll(
          async () =>
            (await readInvokedCalls(page)).filter((c) => c.cmd === "save_security_policy").length,
        )
        .toBeGreaterThanOrEqual(4);
      await expect(page.getByText("已保存", { exact: true })).toHaveCount(0);
      await settle(page);
      // 工具权限行 SegmentedControl 均为 32px 标准高。
      const securityMetrics = await assertSettingsControlWidths(page.getByRole("main"), {
        minFields: 0,
      });
      expect(securityMetrics.segmentedHeights.length).toBeGreaterThanOrEqual(5);
      await saveAcceptanceScreenshot(page, testInfo, `t062-settings-security-${scheme}.png`);

      // 5. 跨分类实时搜索设置项 + 空结果态验证（顶栏不重复显示页面大标题）。
      const searchBox = page.getByRole("searchbox", { name: "搜索设置" });
      await searchBox.fill("terminal_exec");
      await expect(page.getByRole("banner")).not.toContainText("搜索结果");
      await expect(page.getByRole("heading", { level: 1, name: "搜索结果" })).toBeVisible();
      await expect(page.getByRole("radiogroup", { name: "终端命令" })).toBeVisible();
      await settle(page);
      await saveAcceptanceScreenshot(page, testInfo, `t062-settings-search-${scheme}.png`);

      await searchBox.fill("不存在的设置项xyz");
      await expect(page.getByRole("heading", { level: 2, name: "未找到匹配的设置项" })).toBeVisible();
      await settle(page);
      await saveAcceptanceScreenshot(page, testInfo, `t062-settings-search-empty-${scheme}.png`);
      await page.getByRole("button", { name: "清除搜索" }).click();
      await expect(searchBox).toHaveValue("");
      await expect(page.getByRole("heading", { level: 1, name: "安全与权限" })).toBeVisible();

      // 6. 切到“关于”Tab 并截图核验后返回对话，验证首页输入框自适应撑高在 140px 上限封顶滚动态与清空回缩。
      await page.getByRole("tab", { name: "关于" }).click();
      await expect(page.getByRole("heading", { level: 1, name: "关于" })).toBeVisible();
      await expect(page.getByRole("button", { name: "复制信息" })).toBeVisible();
      await settle(page);
      await saveAcceptanceScreenshot(page, testInfo, `t062-settings-about-${scheme}.png`);
      await page.getByRole("button", { name: "返回对话" }).click();
      await expect(page.getByRole("navigation", { name: "侧栏" })).toBeVisible();

      const composer = page.getByLabel("输入消息");
      const emptyMetrics = await composer.evaluate((el) => ({
        clientHeight: el.clientHeight,
        scrollHeight: el.scrollHeight,
      }));
      expect(emptyMetrics.clientHeight).toBeLessThanOrEqual(48);

      const multiLines = Array.from({ length: 12 }, (_, idx) => `第 ${idx + 1} 行多行需求输入测试内容`).join("\n");
      await composer.fill(multiLines);
      const overflowMetrics = await composer.evaluate((el) => ({
        clientHeight: el.clientHeight,
        scrollHeight: el.scrollHeight,
      }));
      expect(overflowMetrics.clientHeight).toBeGreaterThan(emptyMetrics.clientHeight);
      expect(overflowMetrics.clientHeight).toBeLessThanOrEqual(141);
      expect(overflowMetrics.scrollHeight).toBeGreaterThan(overflowMetrics.clientHeight);
      await settle(page);
      await saveAcceptanceScreenshot(page, testInfo, `t029-composer-scroll-${scheme}.png`);

      await composer.fill("");
      const resetMetrics = await composer.evaluate((el) => ({
        clientHeight: el.clientHeight,
      }));
      expect(resetMetrics.clientHeight).toBeLessThanOrEqual(48);

      // 7. 切至 880x560 最小窗口尺寸：核验输入舱按 22vh 自动收敛至 <=125px、新会话空态底部输入舱向上弹层零裁切，且弹窗主体独立滚动、底栏按钮始终在视口内。
      await page.setViewportSize({ width: 880, height: 560 });
      await composer.fill(multiLines);
      const minWindowComposer = await composer.evaluate((el) => ({
        clientHeight: el.clientHeight,
        scrollHeight: el.scrollHeight,
      }));
      expect(minWindowComposer.clientHeight).toBeLessThanOrEqual(125);
      expect(minWindowComposer.scrollHeight).toBeGreaterThan(minWindowComposer.clientHeight);
      await composer.fill("");

      // 新建空白会话进入就绪空态：无起手卡片与模型副标题、输入舱固定在底部，且 880x560 最小窗口高度下向上弹层顶部不越过顶栏/画布顶边。
      await page.getByRole("button", { name: "新建会话" }).click();
      const emptyHeading = page.getByRole("heading", { level: 1, name: "开始新对话" });
      await expect(emptyHeading).toBeVisible();
      await expect(emptyHeading.locator("xpath=..//p")).toHaveCount(0);
      await expect(page.getByRole("button", { name: /审阅当前改动/ })).toHaveCount(0);
      await expect(page.locator("[data-composer-dock]")).toBeVisible();
      await assertChatLayoutInvariants(page);
      await settle(page);
      await saveAcceptanceScreenshot(page, testInfo, `t063-chat-empty-${scheme}.png`);
      const minBannerBox = await page.getByRole("banner").boundingBox();
      const minSheetBox = await page.locator("[data-canvas-sheet]").boundingBox();
      expect(minBannerBox && minSheetBox).toBeTruthy();

      await page.getByRole("button", { name: /模型配置/ }).click();
      const minModelDialog = page.getByRole("dialog", { name: "切换模型" });
      await expect(minModelDialog).toBeVisible();
      const minModelBox = await minModelDialog.boundingBox();
      expect(minModelBox).not.toBeNull();
      if (minModelBox && minBannerBox && minSheetBox) {
        expect(minModelBox.y).toBeGreaterThanOrEqual(minSheetBox.y);
        expect(minModelBox.y).toBeGreaterThanOrEqual(minBannerBox.y + minBannerBox.height - 1);
      }
      await expect(minModelDialog.getByRole("searchbox", { name: "全局搜索所有模型" })).toBeVisible();
      await page.keyboard.press("Escape");
      await expect(minModelDialog).toBeHidden();

      await page.getByRole("button", { name: "绑定会话工作区" }).click();
      const minWsDialog = page.getByRole("dialog", { name: "会话工作区" });
      await expect(minWsDialog).toBeVisible();
      const minWsBox = await minWsDialog.boundingBox();
      expect(minWsBox).not.toBeNull();
      if (minWsBox && minBannerBox && minSheetBox) {
        expect(minWsBox.y).toBeGreaterThanOrEqual(minSheetBox.y);
        expect(minWsBox.y).toBeGreaterThanOrEqual(minBannerBox.y + minBannerBox.height - 1);
      }
      await page.keyboard.press("Escape");
      await expect(minWsDialog).toBeHidden();

      await page.getByRole("button", { name: "设置", exact: true }).click();
      await page.getByRole("tab", { name: "模型广场" }).click();
      await page.getByRole("button", { name: "编辑 Anthropic 官方" }).click();
      const compactDialog = page.getByRole("dialog", { name: "编辑服务商：Anthropic 官方" });
      await expect(compactDialog).toBeVisible();
      const saveBtnBox = await compactDialog.getByRole("button", { name: "保存配置" }).boundingBox();
      expect(saveBtnBox).not.toBeNull();
      if (saveBtnBox) {
        expect(saveBtnBox.y + saveBtnBox.height).toBeLessThanOrEqual(560);
      }
      const dialogScrollable = await compactDialog.evaluate((dialogEl) => {
        const scroller = dialogEl.querySelector(".overflow-y-auto");
        if (!scroller) return null;
        return {
          clientHeight: scroller.clientHeight,
          scrollHeight: scroller.scrollHeight,
        };
      });
      expect(dialogScrollable).not.toBeNull();
      if (dialogScrollable) {
        expect(dialogScrollable.scrollHeight).toBeGreaterThan(dialogScrollable.clientHeight);
      }
      await settle(page);
      await saveAcceptanceScreenshot(page, testInfo, `t029-min-window-dialog-${scheme}.png`);
      await compactDialog.getByRole("button", { name: "取消" }).click();
      await expect(compactDialog).toHaveCount(0);

      // 校验核心 IPC 命令均按契约触发，且 save_security_policy 绝不携带 enableHighRiskCommandBaseline。
      const commands = await readInvokedCommands(page);
      expect(commands).toContain("get_runtime_status");
      expect(commands).toContain("get_security_policy");
      expect(commands).toContain("set_active_model");
      expect(commands).toContain("set_reasoning_effort");
      expect(commands).toContain("set_model_favorite");
      expect(commands).toContain("set_max_steps");
      expect(commands).toContain("sync_provider_models");
      expect(commands).toContain("test_provider_model");
      expect(commands).toContain("save_provider_profile");
      expect(commands).toContain("delete_provider_profile");
      expect(commands).toContain("save_security_policy");

      const calls = await readInvokedCalls(page);
      const savePolicyCalls = calls.filter((c) => c.cmd === "save_security_policy");
      expect(savePolicyCalls.length).toBeGreaterThanOrEqual(4);
      for (const call of savePolicyCalls) {
        const payload = (call.args as { input?: Record<string, unknown> })?.input;
        expect(payload).toBeDefined();
        expect("enableHighRiskCommandBaseline" in (payload ?? {})).toBe(false);
      }
      const lastPolicyPayload = (
        savePolicyCalls.at(-1)?.args as {
          input?: {
            builtinDefaults?: { fileWrite?: string; fileEdit?: string };
            customRules?: Array<{ commandPattern?: string }>;
            deniedPathPatterns?: string[];
          };
        }
      )?.input;
      expect(lastPolicyPayload?.builtinDefaults).toMatchObject({
        fileWrite: "ask",
        fileEdit: "deny",
      });
      expect(lastPolicyPayload?.customRules?.some((r) => r.commandPattern === "git status*")).toBe(
        true,
      );
      expect(lastPolicyPayload?.deniedPathPatterns).toContain("**/*.secret");

      expect(errors.pageErrors).toEqual([]);
      expect(errors.consoleErrors).toEqual([]);
    });

    test("T-060 服务商预设新建自动同步、自定义展开高级、智谱无列模型预置与同步失败提示", async ({
      page,
    }, testInfo) => {
      const errors = trackPageErrors(page);

      await installTauriMock(page, {
        platform: "windows",
        apiKeyConfigured: true,
        refreshModelsResponses: [
          ["deepseek-chat", "deepseek-reasoner"],
          {
            code: "PROVIDER_ERROR",
            message: "上游模型接口返回 401 未授权",
            retryable: false,
          },
        ],
      });

      await page.goto("/");
      // 主侧栏宽度固定 248px，切入设置后设置导航侧栏保持等宽零跳动。
      await assertSidebarWidth(page.getByRole("navigation", { name: "侧栏" }), 248);
      await page.getByRole("button", { name: "设置", exact: true }).click();
      await page.getByRole("tab", { name: "模型广场" }).click();
      await expect(page.getByRole("heading", { level: 1, name: "模型广场" })).toBeVisible();

      // T-066：每个厂商标识渲染单一内联 24x24 官方 logo；单色标识（OpenAI、OpenRouter、Moonshot）通过 currentColor
      // 自动跟随主题前景色，Anthropic 使用 Claude 官方橙色。已配置的 Anthropic 不进快速添加网格，图标在它的配置卡上。
      const quickAdd = page.getByRole("heading", { level: 2, name: "快速添加" }).locator("xpath=following-sibling::div[1]");
      const expectedFg = scheme === "light" ? "rgb(24, 26, 31)" : "rgb(241, 243, 247)";
      const logoScopes = [
        ["anthropic", page.getByRole("article", { name: "Anthropic 默认" })],
        ...(["openai", "deepseek", "openrouter", "moonshot", "zhipu", "dashscope", "custom"] as const).map(
          (preset) => [preset, quickAdd] as const,
        ),
      ] as const;
      for (const [preset, scope] of logoScopes) {
        const icon = scope.locator(`svg[data-provider-icon="${preset}"]`);
        await expect(icon).toHaveCount(1);
        await expect(icon).toBeVisible();
        if (preset === "openai" || preset === "openrouter" || preset === "moonshot") {
          await expect(icon).toHaveCSS("color", expectedFg);
        }
      }
      await expect(
        page.getByRole("article", { name: "Anthropic 默认" }).locator('svg[data-provider-icon="anthropic"] path').first(),
      ).toHaveAttribute("fill", /#d97757/i);
      await saveAcceptanceScreenshot(page, testInfo, `t066-provider-logos-${scheme}.png`);

      // 强制主题与系统配色相反时，单色品牌标识的 currentColor 立即跟随强制主题切换。
      const forced = scheme === "light" ? "dark" : "light";
      const forcedFg = forced === "light" ? "rgb(24, 26, 31)" : "rgb(241, 243, 247)";
      await page.evaluate((theme) => {
        document.documentElement.dataset.theme = theme;
      }, forced);
      const openAiLogo = quickAdd.locator('svg[data-provider-icon="openai"]');
      await expect(openAiLogo).toHaveCSS("color", forcedFg);
      await page.evaluate(() => {
        delete document.documentElement.dataset.theme;
      });
      await expect(openAiLogo).toHaveCSS("color", expectedFg);

      // 1. 通过“快速添加”点击 DeepSeek 预设：自动预选服务商与名称、填 API 密钥保存并自动同步成功。
      await page.getByRole("button", { name: "DeepSeek" }).click();
      let dialog = page.getByRole("dialog", { name: "添加服务商" });
      await expect(dialog).toBeVisible();
      await expect(dialog.getByLabel("配置名称")).toHaveValue("DeepSeek");
      await expect(dialog.getByLabel("Base URL")).toHaveCount(0);
      await expect(dialog.getByRole("button", { name: /高级选项/ })).toHaveCount(0);
      await dialog.getByLabel("API 密钥").fill("sk-ds-e2e-token");
      await dialog.getByRole("button", { name: "保存配置" }).click();
      await expect(dialog).toHaveCount(0);
      await expect(page.getByRole("status")).toHaveText("配置已保存，已同步 2 个模型");
      await expect(page.getByRole("article", { name: "DeepSeek" })).toBeVisible();
      await settle(page);
      await saveAcceptanceScreenshot(page, testInfo, `t060-deepseek-preset-synced-${scheme}.png`);

      // 2. 新建自定义 OpenAI Chat 并展开「高级」查看「流式用量统计」Switch。
      await page.getByRole("button", { name: "添加服务商" }).click();
      dialog = page.getByRole("dialog", { name: "添加服务商" });
      await selectCustomOption(page, "服务商", "自定义");
      await expect(dialog.getByLabel("配置名称")).toHaveValue("");
      await dialog.getByLabel("配置名称").fill("自建 OpenAI Chat");
      await selectCustomOption(page, "接口类型", "OpenAI Chat Completions");
      await dialog.getByLabel("Base URL").fill("https://relay.example.com");
      const advancedBtn = dialog.getByRole("button", { name: /高级选项/ });
      await expect(advancedBtn).toHaveAttribute("aria-expanded", "false");
      await advancedBtn.click();
      await expect(advancedBtn).toHaveAttribute("aria-expanded", "true");
      await expect(dialog.getByRole("switch", { name: "流式用量统计" })).toBeVisible();
      await settle(page);
      // 服务商 / 接口类型 Select 不再按选项文字缩窄，与名称、Base URL、密钥、手动添加模型同宽。
      await assertSettingsControlWidths(dialog, { minFields: 6 });
      await saveAcceptanceScreenshot(page, testInfo, `t060-custom-openai-chat-advanced-${scheme}.png`);
      await dialog.getByRole("button", { name: "取消" }).click();
      await expect(dialog).toHaveCount(0);

      // 3. 新建智谱预设：预置常用模型、不显示同步按钮且无「高级」。
      await page.getByRole("button", { name: "智谱" }).click();
      dialog = page.getByRole("dialog", { name: "添加服务商" });
      await expect(dialog.getByLabel("配置名称")).toHaveValue("智谱");
      await expect(dialog.getByRole("button", { name: /高级选项/ })).toHaveCount(0);
      await expect(dialog.getByRole("button", { name: "同步模型" })).toHaveCount(0);
      await expect(
        dialog.getByText("该服务商未提供模型列表接口，已预置常用模型，可手动补充"),
      ).toBeVisible();
      await expect(dialog.getByRole("list", { name: "模型列表" })).toContainText("glm-5.4");
      await settle(page);
      await saveAcceptanceScreenshot(page, testInfo, `t060-zhipu-preset-no-listing-${scheme}.png`);
      await dialog.getByRole("button", { name: "取消" }).click();
      await expect(dialog).toHaveCount(0);

      // 4. 新建 OpenAI 预设保存后自动同步失败：展示 role=alert 原因提示，且服务商已保存在列表中。
      await page.getByRole("button", { name: "OpenAI" }).click();
      dialog = page.getByRole("dialog", { name: "添加服务商" });
      await expect(dialog.getByLabel("配置名称")).toHaveValue("OpenAI");
      await dialog.getByLabel("API 密钥").fill("sk-openai-bad-key");
      await dialog.getByRole("button", { name: "保存配置" }).click();
      await expect(dialog).toHaveCount(0);
      const syncAlert = page.getByRole("alert");
      await expect(syncAlert).toBeVisible();
      await expect(syncAlert).toContainText(
        "配置已保存，但模型同步失败：上游模型接口返回 401 未授权。可稍后重试同步或手动添加模型",
      );
      await expect(page.getByRole("article", { name: "OpenAI" })).toBeVisible();
      await settle(page);
      await saveAcceptanceScreenshot(page, testInfo, `t060-auto-sync-failed-${scheme}.png`);

      const commands = await readInvokedCommands(page);
      expect(commands.filter((cmd) => cmd === "refresh_provider_models")).toHaveLength(2);
      expect(errors.pageErrors).toEqual([]);
      expect(errors.consoleErrors).toEqual([]);
    });
  });
}

test("tauri-mock 支持 refresh_provider_models 成功写回、收敛、前置校验与失败路径", async ({
  page,
}) => {
  await installTauriMock(page, {
    platform: "windows",
    runtimeStatus: {
      platform: "windows",
      activeProfileId: "ds-1",
      activeModel: "deepseek-old",
      reasoningEffort: "high",
      maxSteps: null,
      profiles: [
        {
          id: "ds-1",
          name: "DeepSeek",
          preset: "deepseek",
          protocol: "openai_chat_completions",
          baseUrl: "https://api.deepseek.com",
          maxOutputTokens: null,
          syncedModels: ["deepseek-old"],
          customModels: ["manual-keep"],
          supportsModelListing: true,
          apiKeyConfigured: true,
        },
        {
          id: "ds-nokey",
          name: "DeepSeek 无密钥",
          preset: "deepseek",
          protocol: "openai_chat_completions",
          baseUrl: "https://api.deepseek.com",
          maxOutputTokens: null,
          syncedModels: [],
          customModels: [],
          supportsModelListing: true,
          apiKeyConfigured: false,
        },
        {
          id: "zhipu-1",
          name: "智谱",
          preset: "zhipu",
          protocol: "openai_chat_completions",
          baseUrl: "https://open.bigmodel.cn/api/paas",
          maxOutputTokens: null,
          syncedModels: [],
          customModels: ["glm-5.4"],
          supportsModelListing: false,
          apiKeyConfigured: true,
        },
        {
          id: "custom-race",
          name: "自定义竞态连接",
          preset: "custom",
          protocol: "openai_chat_completions",
          baseUrl: "https://relay-a.example.com",
          custom: {
            protocol: "openai_chat_completions",
            baseUrl: "https://relay-a.example.com",
            includeUsage: true,
          },
          maxOutputTokens: null,
          syncedModels: ["m-old"],
          customModels: [],
          supportsModelListing: true,
          apiKeyConfigured: true,
        },
      ],
    },
    refreshModelsResponses: [
      ["deepseek-v4-pro", "deepseek-flash"],
      { code: "PROVIDER_ERROR", message: "上游模型列表超时", retryable: true },
      { models: ["stale-after-url-change"], delayMs: 40 },
      { models: ["stale-after-delete"], delayMs: 40 },
    ],
  });

  await page.goto("/");

  const result = await page.evaluate(async () => {
    const internals = (
      window as unknown as {
        __TAURI_INTERNALS__: {
          invoke: (cmd: string, args?: Record<string, unknown>) => Promise<unknown>;
        };
      }
    ).__TAURI_INTERNALS__;

    const invokeCatch = async (cmd: string, args?: Record<string, unknown>) => {
      try {
        return { ok: true as const, value: await internals.invoke(cmd, args) };
      } catch (error) {
        return { ok: false as const, error };
      }
    };

    const unsupportedErr = await invokeCatch("refresh_provider_models", {
      input: { profileId: "zhipu-1" },
    });
    const missingKeyErr = await invokeCatch("refresh_provider_models", {
      input: { profileId: "ds-nokey" },
    });
    const success = await invokeCatch("refresh_provider_models", {
      input: { profileId: "ds-1" },
    });
    const providerErr = await invokeCatch("refresh_provider_models", {
      input: { profileId: "ds-1" },
    });
    const afterFailureStatus = await internals.invoke("get_runtime_status");

    // delayMs 挂起期间修改自定义配置 baseUrl -> 返回并发变更冲突且不覆盖 syncedModels。
    const pendingUrlConflict = invokeCatch("refresh_provider_models", {
      input: { profileId: "custom-race" },
    });
    await internals.invoke("save_provider_profile", {
      input: {
        id: "custom-race",
        name: "自定义竞态连接",
        preset: "custom",
        custom: {
          protocol: "openai_chat_completions",
          baseUrl: "https://relay-a.example.com/v2",
          includeUsage: true,
        },
        syncedModels: ["m-old"],
        customModels: [],
      },
    });
    const urlConflictErr = await pendingUrlConflict;
    const afterUrlConflictStatus = await internals.invoke("get_runtime_status");

    // delayMs 挂起期间删除配置 -> 返回并发变更冲突且已删配置不会回写。
    const pendingDeleteConflict = invokeCatch("refresh_provider_models", {
      input: { profileId: "custom-race" },
    });
    await internals.invoke("delete_provider_profile", {
      input: { profileId: "custom-race" },
    });
    const deleteConflictErr = await pendingDeleteConflict;
    const afterDeleteConflictStatus = await internals.invoke("get_runtime_status");

    return {
      unsupportedErr,
      missingKeyErr,
      success,
      providerErr,
      afterFailureStatus,
      urlConflictErr,
      afterUrlConflictStatus,
      deleteConflictErr,
      afterDeleteConflictStatus,
    };
  });

  expect(result.unsupportedErr).toEqual({
    ok: false,
    error: expect.objectContaining({ code: "INVALID_INPUT" }),
  });
  expect(result.missingKeyErr).toEqual({
    ok: false,
    error: expect.objectContaining({ code: "MISSING_API_KEY" }),
  });
  expect(result.success.ok).toBe(true);
  if (result.success.ok) {
    const status = result.success.value as {
      activeModel: string | null;
      reasoningEffort: string | null;
      profiles: Array<{
        id: string;
        syncedModels: string[];
        customModels: string[];
      }>;
    };
    expect(status.activeModel).toBe("deepseek-v4-pro");
    expect(status.reasoningEffort).toBe("high");
    const ds = status.profiles.find((p) => p.id === "ds-1");
    expect(ds?.syncedModels).toEqual(["deepseek-v4-pro", "deepseek-flash"]);
    expect(ds?.customModels).toEqual(["manual-keep"]);
  }
  expect(result.providerErr).toEqual({
    ok: false,
    error: { code: "PROVIDER_ERROR", message: "上游模型列表超时", retryable: true },
  });
  expect(result.afterFailureStatus).toEqual(result.success.ok ? result.success.value : null);

  expect(result.urlConflictErr).toEqual({
    ok: false,
    error: {
      code: "INVALID_INPUT",
      message: "连接配置在同步期间已变更，请重试",
      retryable: false,
    },
  });
  const afterUrlProfiles = (
    result.afterUrlConflictStatus as {
      profiles: Array<{ id: string; baseUrl: string; syncedModels: string[] }>;
    }
  ).profiles;
  expect(afterUrlProfiles.find((p) => p.id === "custom-race")).toMatchObject({
    baseUrl: "https://relay-a.example.com/v2",
    syncedModels: ["m-old"],
  });

  expect(result.deleteConflictErr).toEqual({
    ok: false,
    error: {
      code: "INVALID_INPUT",
      message: "连接配置在同步期间已变更，请重试",
      retryable: false,
    },
  });
  const afterDeleteProfiles = (
    result.afterDeleteConflictStatus as { profiles: Array<{ id: string }> }
  ).profiles;
  expect(afterDeleteProfiles.some((p) => p.id === "custom-race")).toBe(false);
});
