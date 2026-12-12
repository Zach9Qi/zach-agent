import { expect, test } from "@playwright/test";

import {
  expectNoRuntimeErrors,
  getSidebar,
  openSettingsTab,
  selectCustomOption,
  sendChatMessage,
  settleTransitions,
  trackPageErrors,
} from "./helpers";
import {
  assertChatLayoutInvariants,
  assertSettingsControlWidths,
  assertSidebarWidth,
} from "./layout-invariants";
import {
  DUAL_SCHEMES,
  saveAcceptanceScreenshot,
  shouldRunFunctionalScheme,
} from "./screenshot";
import { installTauriMock, readInvokedCalls, readInvokedCommands } from "./tauri-mock";
import type { TauriMockHandlers } from "./tauri-mock";

function createMultiProviderMockOptions(): TauriMockHandlers {
  return {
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
          modelOverrides: {},
          resolvedModels: {
            "claude-sonnet-4-5": {
              displayName: "Claude Sonnet 4.5",
              contextWindow: 1_000_000,
              contextWindowSource: "catalog",
              maxOutputTokens: 64_000,
              pricing: { inputPerMillion: 3, outputPerMillion: 15, cacheReadPerMillion: 0.3 },
              pricingSource: "catalog",
            },
            "claude-3-7-sonnet": {
              displayName: "Claude Sonnet 3.7",
              contextWindow: 200_000,
              contextWindowSource: "catalog",
              pricing: { inputPerMillion: 3, outputPerMillion: 15 },
              pricingSource: "catalog",
            },
            "claude-opus-4-1": {
              displayName: "Claude Opus 4.1",
              contextWindow: 200_000,
              contextWindowSource: "catalog",
              pricing: { inputPerMillion: 15, outputPerMillion: 75 },
              pricingSource: "catalog",
            },
            "claude-custom-lab": {
              contextWindow: 32_768,
              contextWindowSource: "default",
            },
          },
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
          modelOverrides: {},
          resolvedModels: {
            "claude-sonnet-4-5": {
              displayName: "Claude Sonnet 4.5",
              contextWindow: 1_000_000,
              contextWindowSource: "catalog_inferred",
              pricing: { inputPerMillion: 3, outputPerMillion: 15 },
              pricingSource: "catalog_inferred",
            },
          },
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
          modelOverrides: {},
          resolvedModels: {
            "deepseek-chat": {
              displayName: "DeepSeek V3",
              contextWindow: 128_000,
              contextWindowSource: "catalog_inferred",
              pricing: { inputPerMillion: 0.28, outputPerMillion: 0.42 },
              pricingSource: "catalog_inferred",
            },
            "qwen-max": {
              displayName: "Qwen Max",
              contextWindow: 131_072,
              contextWindowSource: "catalog_inferred",
              pricing: { inputPerMillion: 1.6, outputPerMillion: 6.4 },
              pricingSource: "catalog_inferred",
            },
          },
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
          modelOverrides: {},
          resolvedModels: {
            "gpt-5": {
              displayName: "GPT-5",
              contextWindow: 400_000,
              contextWindowSource: "catalog",
              pricing: { inputPerMillion: 1.25, outputPerMillion: 10 },
              pricingSource: "catalog",
            },
            "o4-mini": {
              displayName: "o4-mini",
              contextWindow: 200_000,
              contextWindowSource: "catalog",
              pricing: { inputPerMillion: 1.1, outputPerMillion: 4.4 },
              pricingSource: "catalog",
            },
          },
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
  };
}

for (const scheme of DUAL_SCHEMES) {
  test.describe(`T-024/T-028 独立多 Tab 设置页、自定义 Select、多协议配置与安全策略（${scheme}）`, () => {
    test.use({ colorScheme: scheme });

    test("同协议多配置管理、ModelSwitcher 分栏浮层与模型广场批量测试", async ({
      page,
    }, testInfo) => {
      const errors = trackPageErrors(page);
      await installTauriMock(page, createMultiProviderMockOptions());

      await page.goto("/");
      await assertSidebarWidth(getSidebar(page), 220);

      // 1. ModelSwitcher 固定高度左右分栏浮层：全局/局部搜索、收藏/最近使用、思考开关与顶栏模型广场入口。
      const switcherTrigger = page.getByRole("button", { name: "模型配置：claude-sonnet-4-5" });
      await expect(switcherTrigger).toBeVisible();
      await switcherTrigger.click();

      const switcherDialog = page.getByRole("dialog", { name: "切换模型" });
      await expect(switcherDialog).toBeVisible();
      const switcherNav = switcherDialog.getByRole("navigation", { name: "模型分类与服务商" });
      await expect(switcherNav).toContainText("Anthropic 官方");
      await expect(switcherNav).toContainText("OpenAI Chat 网关");
      await expect(switcherNav).not.toContainText("OpenAI Chat 网关 · OpenAI Chat");
      await expect(
        switcherNav.getByRole("button", { name: /Anthropic 官方/ }),
      ).toHaveAttribute("aria-pressed", "true");

      await switcherNav.getByRole("button", { name: /Anthropic 企业中转/ }).click();
      await expect(switcherDialog.getByText("未配密钥")).toBeVisible();
      await switcherNav.getByRole("button", { name: /Anthropic 官方/ }).click();

      const favTabBtn = switcherNav.getByRole("button", { name: /^收藏/ });
      const recentTabBtn = switcherNav.getByRole("button", { name: /^最近使用/ });
      const favTabBox = await favTabBtn.boundingBox();
      const recentTabBox = await recentTabBtn.boundingBox();
      expect(favTabBox && recentTabBox && favTabBox.y < recentTabBox.y).toBe(true);
      const initialBox = await switcherDialog.boundingBox();
      expect(initialBox).not.toBeNull();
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

      const modelFontFamily = await switcherDialog
        .getByRole("button", { name: "claude-sonnet-4-5", exact: true })
        .evaluate((el) => window.getComputedStyle(el).fontFamily.toLowerCase());
      expect(modelFontFamily).not.toMatch(/mono|consolas|menlo|cascadia/);

      await expect(switcherDialog.getByRole("button", { name: /设置 .* 推理强度/ })).toHaveCount(0);
      await switcherDialog.getByRole("button", { name: "收藏 claude-sonnet-4-5" }).click();
      const thinkingSwitch = switcherDialog.getByRole("switch", { name: "思考" });
      await expect(thinkingSwitch).toHaveAttribute("aria-checked", "false");
      await thinkingSwitch.click();
      const effortGroup = switcherDialog.getByRole("radiogroup", { name: "思考强度" });
      await effortGroup.getByRole("radio", { name: "高", exact: true }).click();
      await expect(
        page.getByRole("button", { name: "模型配置：claude-sonnet-4-5 · 高" }),
      ).toBeVisible();
      const afterEffortBox = await switcherDialog.boundingBox();
      expect(Math.abs((afterEffortBox?.height ?? 0) - (initialBox?.height ?? 0))).toBeLessThanOrEqual(1);
      await settleTransitions(page);
      await saveAcceptanceScreenshot(page, testInfo, `t063-model-switcher-${scheme}.png`);

      // 验证搜索/收藏切换期间高度零抖动与紧凑单行高度。
      const providerSearch = switcherDialog.getByRole("searchbox", { name: "搜索服务商" });
      await providerSearch.fill("OpenAI");
      await expect(switcherNav.getByRole("button", { name: /OpenAI Chat 网关/ })).toBeVisible();
      await expect(switcherNav.getByRole("button", { name: /Anthropic 官方/ })).toHaveCount(0);
      const afterProviderFilterBox = await switcherDialog.boundingBox();
      expect(
        Math.abs((afterProviderFilterBox?.height ?? 0) - (initialBox?.height ?? 0)),
      ).toBeLessThanOrEqual(1);
      await providerSearch.fill("");

      await favTabBtn.click();
      const favRowBtn = switcherDialog.getByRole("button", {
        name: /claude-sonnet-4-5.*Anthropic 官方/,
      });
      await expect(favRowBtn).toBeVisible();
      expect((await favRowBtn.boundingBox())?.height ?? 99).toBeLessThanOrEqual(32);

      const globalSearch = switcherDialog.getByRole("searchbox", { name: "全局搜索所有模型" });
      await globalSearch.fill("deepseek");
      await expect(switcherDialog.getByText("全局搜索结果")).toBeVisible();
      await switcherDialog.getByRole("button", { name: "deepseek-chat", exact: true }).click();
      await expect(switcherDialog).toBeHidden();
      await expect(
        page.getByRole("button", { name: "模型配置：deepseek-chat · 高" }),
      ).toBeVisible();

      // 仅切换模型不写入“最近使用”，实际发送消息后写入。
      await sendChatMessage(page, "测试最近使用模型记录");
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
      expect((await recentRowBtn.boundingBox())?.height ?? 99).toBeLessThanOrEqual(32);
      await reopenedSwitcher.getByRole("button", { name: "前往模型广场" }).click();

      // 2. 模型广场：双列卡片布局、模型测试区定位与跨服务商同名区分、批量测试与单处报错。
      await expect(page.getByRole("navigation", { name: "侧栏" })).toHaveCount(0);
      const settingsNav = page.getByRole("navigation", { name: "设置导航" });
      await assertSidebarWidth(settingsNav, 220);
      await expect(page.getByRole("heading", { level: 1, name: "模型广场" })).toBeVisible();

      const antCard = page.getByRole("article", { name: "Anthropic 官方" });
      const relayCard = page.getByRole("article", { name: "Anthropic 企业中转" });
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
      const quickAddBox = await quickAddHeading.boundingBox();
      const testRegionBox = await testRegion.boundingBox();
      expect(quickAddBox && testRegionBox && testRegionBox.y > quickAddBox.y).toBe(true);

      const dupProviderTags = testRegion.locator('[data-duplicate-model="true"]');
      await expect(dupProviderTags).toHaveCount(2);
      await expect(dupProviderTags.nth(0)).toHaveText("Anthropic 官方");
      await expect(dupProviderTags.nth(1)).toHaveText("Anthropic 企业中转");
      await testRegion.scrollIntoViewIfNeeded();
      await settleTransitions(page);
      await saveAcceptanceScreenshot(page, testInfo, `t063-model-plaza-all-${scheme}.png`);

      const testModelList = testRegion.getByRole("list", { name: "待测模型列表" });
      const scrollMetrics = await testModelList.evaluate((el) => ({
        clientHeight: el.clientHeight,
        scrollHeight: el.scrollHeight,
      }));
      expect(scrollMetrics.clientHeight).toBeLessThanOrEqual(302);
      expect(scrollMetrics.scrollHeight).toBeGreaterThan(scrollMetrics.clientHeight);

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
      await settleTransitions(page);
      await saveAcceptanceScreenshot(page, testInfo, `t063-model-plaza-${scheme}.png`);

      const commands = await readInvokedCommands(page);
      expect(commands).toContain("get_runtime_status");
      expect(commands).toContain("set_active_model");
      expect(commands).toContain("set_reasoning_effort");
      expect(commands).toContain("set_model_favorite");
      expect(commands).toContain("test_provider_model");
      expectNoRuntimeErrors(errors);
    });

    if (shouldRunFunctionalScheme(scheme)) {
      test("设置页通用、编辑与删除弹窗、安全策略持久化与跨分类搜索", async ({ page }, testInfo) => {
      const errors = trackPageErrors(page);
      await installTauriMock(page, createMultiProviderMockOptions());

      await page.goto("/");
      await openSettingsTab(page, "通用");
      await expect(page.locator("select")).toHaveCount(0);

      // 1. 通用 Tab：局部主题缩略图真实渲染亮/暗底色与单轮步数上限。
      await expect(page.getByRole("heading", { level: 1, name: "通用" })).toBeVisible();
      const themeGroup = page.getByRole("radiogroup", { name: "主题外观" });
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
      await unlimitedSwitch.click();
      await page.getByLabel("单轮步数上限").fill("30");
      await page.getByRole("button", { name: "保存", exact: true }).click();
      await expect(page.getByText("已保存为 30 步")).toBeVisible();
      await settleTransitions(page);
      await assertSettingsControlWidths(page.getByRole("main"), { minFields: 0 });
      await saveAcceptanceScreenshot(page, testInfo, `t062-settings-general-${scheme}.png`);

      // 2. 模型广场编辑弹窗（宽度对齐 + 同步保留自定义模型）与删除二次确认。
      await page.getByRole("tab", { name: "模型广场" }).click();
      await page.getByRole("button", { name: "编辑 Anthropic 官方" }).click();
      const profileDialog = page.getByRole("dialog", { name: "编辑服务商：Anthropic 官方" });
      await profileDialog.getByRole("button", { name: /高级选项/ }).click();
      await profileDialog.getByLabel("最大输出 Token").fill("16384");
      await profileDialog.getByRole("button", { name: "同步模型" }).click();
      const modelList = profileDialog.getByRole("list", { name: "模型列表" });
      await expect(modelList.getByText("claude-opus-4-1")).toBeVisible();
      await expect(modelList.getByText("claude-custom-lab")).toBeVisible();
      await settleTransitions(page);
      await assertSettingsControlWidths(profileDialog, { minFields: 4 });
      const clusterMetrics = await profileDialog.evaluate((dialogEl) => {
        const clusters = [...dialogEl.querySelectorAll('div[data-control-width="field"]')].filter((el) => {
          const rect = el.getBoundingClientRect();
          return rect.width > 0 && rect.height > 0;
        });
        return clusters.map((cluster) => {
          const input = cluster.querySelector("input");
          const button = cluster.querySelector("button");
          if (!input || !button) {
            throw new Error("FieldCluster 缺少 input 或 button 子控件");
          }
          const clusterRect = cluster.getBoundingClientRect();
          const inputRect = input.getBoundingClientRect();
          const buttonRect = button.getBoundingClientRect();
          return {
            overflow: cluster.scrollWidth - cluster.clientWidth,
            clusterRight: clusterRect.right,
            inputWidth: inputRect.width,
            inputRight: inputRect.right,
            buttonLeft: buttonRect.left,
            buttonRight: buttonRect.right,
            buttonWidth: buttonRect.width,
          };
        });
      });
      expect(clusterMetrics.length).toBeGreaterThanOrEqual(2);
      for (const m of clusterMetrics) {
        expect(m.overflow).toBeLessThanOrEqual(1);
        expect(m.inputWidth).toBeGreaterThan(100);
        expect(m.buttonWidth).toBeGreaterThanOrEqual(40);
        expect(m.inputRight).toBeLessThanOrEqual(m.buttonLeft + 1);
        expect(m.buttonRight).toBeLessThanOrEqual(m.clusterRight + 1);
      }
      await saveAcceptanceScreenshot(page, testInfo, `t063-model-plaza-dialog-${scheme}.png`);

      // T-097：展开单模型覆写子行，验证 7 个网格输入框无横向溢出且彼此盒模型不重叠。
      await profileDialog
        .getByRole("button", { name: /^设置模型 claude-sonnet-4-5 覆写/ })
        .click();
      await expect(profileDialog.getByLabel("输入单价 ($/1M)")).toBeVisible();
      const subrowMetrics = await modelList.evaluate((listEl) => {
        const labels = [
          "展示名称",
          "上下文窗口",
          "输出 Token 上限",
          "输入单价 ($/1M)",
          "输出单价 ($/1M)",
          "缓存读 ($/1M)",
          "缓存写 ($/1M)",
        ];
        const rects = labels.map((labelText) => {
          const label = Array.from(listEl.querySelectorAll("label")).find(
            (el) => el.textContent?.trim() === labelText,
          );
          const inputId = label?.getAttribute("for");
          const input = inputId ? document.getElementById(inputId) : null;
          if (!input) {
            throw new Error(`未找到模型覆写输入框：${labelText}`);
          }
          const rect = input.getBoundingClientRect();
          return {
            label: labelText,
            left: rect.left,
            right: rect.right,
            top: rect.top,
            bottom: rect.bottom,
            width: rect.width,
          };
        });
        return {
          listOverflow: listEl.scrollWidth - listEl.clientWidth,
          listRight: listEl.getBoundingClientRect().right,
          rects,
        };
      });
      expect(subrowMetrics.listOverflow).toBeLessThanOrEqual(1);
      for (const r of subrowMetrics.rects) {
        expect(r.width, r.label).toBeGreaterThan(40);
        expect(r.right, r.label).toBeLessThanOrEqual(subrowMetrics.listRight + 1);
      }
      for (let i = 0; i < subrowMetrics.rects.length; i += 1) {
        for (let j = i + 1; j < subrowMetrics.rects.length; j += 1) {
          const a = subrowMetrics.rects[i];
          const b = subrowMetrics.rects[j];
          if (!a || !b) continue;
          const overlaps =
            a.left < b.right - 1 &&
            a.right > b.left + 1 &&
            a.top < b.bottom - 1 &&
            a.bottom > b.top + 1;
          expect(overlaps, `${a.label} 与 ${b.label} 发生重叠`).toBe(false);
        }
      }
      await settleTransitions(page);
      await saveAcceptanceScreenshot(page, testInfo, `t097-model-override-subrow-${scheme}.png`);
      await profileDialog.getByRole("button", { name: "完成" }).click();

      await profileDialog.getByRole("button", { name: "保存配置" }).click();
      await expect(profileDialog).toHaveCount(0);

      await page.getByRole("button", { name: "删除 Anthropic 企业中转" }).click();
      const deleteDialog = page.getByRole("dialog", { name: "删除服务商" });
      await expect(deleteDialog.getByRole("button", { name: "取消" })).toBeFocused();
      await settleTransitions(page);
      await saveAcceptanceScreenshot(page, testInfo, `t029-settings-delete-confirm-${scheme}.png`);
      await deleteDialog.getByRole("button", { name: "确认删除" }).click();
      await expect(deleteDialog).toHaveCount(0);

      // 3. 安全与权限 Tab：默认权限模式 SegmentedControl、敏感文件保护路径与无旧契约字段持久化。
      await page.getByRole("tab", { name: "安全与权限" }).click();
      const readOnlyRadio = page
        .getByRole("radiogroup", { name: "新会话默认权限模式" })
        .getByRole("radio", { name: "仅查看" });
      await expect(readOnlyRadio).toHaveCSS("cursor", "pointer");
      await readOnlyRadio.click();

      await page.getByLabel("新增敏感文件保护路径").fill("**/*.secret");
      await page.getByRole("button", { name: "添加", exact: true }).click();
      await expect
        .poll(async () => (await readInvokedCalls(page)).filter((c) => c.cmd === "save_security_policy").length)
        .toBeGreaterThanOrEqual(2);
      await settleTransitions(page);
      const securityMetrics = await assertSettingsControlWidths(page.getByRole("main"), { minFields: 0 });
      expect(securityMetrics.segmentedHeights.length).toBeGreaterThanOrEqual(1);
      await saveAcceptanceScreenshot(page, testInfo, `t062-settings-security-${scheme}.png`);

      // 4. 跨分类搜索与关于 Tab 视觉核验。
      const searchBox = page.getByRole("searchbox", { name: "搜索设置" });
      await searchBox.fill("默认权限");
      await expect(page.getByRole("heading", { level: 1, name: "搜索结果" })).toBeVisible();
      await settleTransitions(page);
      await saveAcceptanceScreenshot(page, testInfo, `t062-settings-search-${scheme}.png`);
      await searchBox.fill("不存在的设置项xyz");
      await expect(page.getByRole("heading", { level: 2, name: "未找到匹配的设置项" })).toBeVisible();
      await settleTransitions(page);
      await saveAcceptanceScreenshot(page, testInfo, `t062-settings-search-empty-${scheme}.png`);
      await page.getByRole("button", { name: "清除搜索" }).click();

      await page.getByRole("tab", { name: "关于" }).click();
      await expect(page.getByRole("button", { name: "复制信息" })).toBeVisible();
      await settleTransitions(page);
      await saveAcceptanceScreenshot(page, testInfo, `t062-settings-about-${scheme}.png`);

      // 校验核心 IPC 契约：save_security_policy 仅传 defaultMode + protectedPaths，绝不回传 workspaceTrust 或旧字段。
      const calls = await readInvokedCalls(page);
      const savePolicyCalls = calls.filter((c) => c.cmd === "save_security_policy");
      for (const call of savePolicyCalls) {
        const payload = (call.args as { input?: Record<string, unknown> })?.input;
        expect("enableHighRiskCommandBaseline" in (payload ?? {})).toBe(false);
        expect("workspaceTrust" in (payload ?? {})).toBe(false);
      }
      const lastPolicyPayload = (
        savePolicyCalls.at(-1)?.args as {
          input?: {
            defaultMode?: string;
            protectedPaths?: string[];
          };
        }
      )?.input;
      expect(lastPolicyPayload?.defaultMode).toBe("read_only");
      expect(lastPolicyPayload?.protectedPaths).toContain("**/*.secret");
      expectNoRuntimeErrors(errors);
      });
    }

    if (shouldRunFunctionalScheme(scheme)) {
      test("输入框 140px 滚动态与 880×560 最小窗口弹层和弹窗几何不变量", async ({
      page,
    }, testInfo) => {
      const errors = trackPageErrors(page);
      await installTauriMock(page, createMultiProviderMockOptions());

      await page.goto("/");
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
      await settleTransitions(page);
      await saveAcceptanceScreenshot(page, testInfo, `t029-composer-scroll-${scheme}.png`);

      await composer.fill("");
      expect(await composer.evaluate((el) => el.clientHeight)).toBeLessThanOrEqual(48);

      // 880×560 最小窗口：输入舱 22vh 收敛、空态输入舱置底且向上弹层零顶边裁切、编辑弹窗主体独立滚动。
      await page.setViewportSize({ width: 880, height: 560 });
      await composer.fill(multiLines);
      const minWindowComposer = await composer.evaluate((el) => ({
        clientHeight: el.clientHeight,
        scrollHeight: el.scrollHeight,
      }));
      expect(minWindowComposer.clientHeight).toBeLessThanOrEqual(125);
      expect(minWindowComposer.scrollHeight).toBeGreaterThan(minWindowComposer.clientHeight);
      await composer.fill("");

      await page.getByRole("button", { name: "新建会话" }).click();
      const emptyHeading = page.getByRole("heading", { level: 1, name: "开始新对话" });
      await expect(emptyHeading).toBeVisible();
      await expect(emptyHeading.locator("xpath=..//p")).toHaveCount(0);
      await expect(page.locator("[data-composer-dock]")).toBeVisible();
      await assertChatLayoutInvariants(page);
      await settleTransitions(page);
      await saveAcceptanceScreenshot(page, testInfo, `t063-chat-empty-${scheme}.png`);

      const minBannerBox = await page.getByRole("banner").boundingBox();
      const minSheetBox = await page.locator("[data-canvas-sheet]").boundingBox();
      expect(minBannerBox && minSheetBox).toBeTruthy();

      await page.getByRole("button", { name: /模型配置/ }).click();
      const minModelDialog = page.getByRole("dialog", { name: "切换模型" });
      const minModelBox = await minModelDialog.boundingBox();
      expect(minModelBox).not.toBeNull();
      if (minModelBox && minBannerBox && minSheetBox) {
        expect(minModelBox.y).toBeGreaterThanOrEqual(minSheetBox.y);
        expect(minModelBox.y).toBeGreaterThanOrEqual(minBannerBox.y + minBannerBox.height - 1);
      }
      await page.keyboard.press("Escape");

      await page.getByRole("button", { name: "绑定会话工作区" }).click();
      const minWsDialog = page.getByRole("dialog", { name: "会话工作区" });
      const minWsBox = await minWsDialog.boundingBox();
      expect(minWsBox).not.toBeNull();
      if (minWsBox && minBannerBox && minSheetBox) {
        expect(minWsBox.y).toBeGreaterThanOrEqual(minSheetBox.y);
        expect(minWsBox.y).toBeGreaterThanOrEqual(minBannerBox.y + minBannerBox.height - 1);
      }
      await page.keyboard.press("Escape");

      await openSettingsTab(page, "模型广场");
      await page.getByRole("button", { name: "编辑 Anthropic 官方" }).click();
      const compactDialog = page.getByRole("dialog", { name: "编辑服务商：Anthropic 官方" });
      const saveBtnBox = await compactDialog.getByRole("button", { name: "保存配置" }).boundingBox();
      expect(saveBtnBox).not.toBeNull();
      if (saveBtnBox) {
        expect(saveBtnBox.y + saveBtnBox.height).toBeLessThanOrEqual(560);
      }
      const dialogScrollable = await compactDialog.evaluate((dialogEl) => {
        const scroller = Array.from(dialogEl.querySelectorAll<HTMLElement>("*")).find((el) => {
          const overflowY = getComputedStyle(el).overflowY;
          return (overflowY === "auto" || overflowY === "scroll") && el.scrollHeight > el.clientHeight;
        });
        return scroller ? { clientHeight: scroller.clientHeight, scrollHeight: scroller.scrollHeight } : null;
      });
      expect(dialogScrollable && dialogScrollable.scrollHeight > dialogScrollable.clientHeight).toBe(true);
      await settleTransitions(page);
      await saveAcceptanceScreenshot(page, testInfo, `t029-min-window-dialog-${scheme}.png`);
      expectNoRuntimeErrors(errors);
      });
    }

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
      await assertSidebarWidth(getSidebar(page), 220);
      await openSettingsTab(page, "模型广场");
      await expect(page.getByRole("heading", { level: 1, name: "模型广场" })).toBeVisible();

      // T-066：厂商内联 24x24 官方 logo 与强制主题 currentColor 响应。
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

      // 1. DeepSeek 预设保存并自动同步成功。
      await page.getByRole("button", { name: "DeepSeek" }).click();
      let dialog = page.getByRole("dialog", { name: "添加服务商" });
      await expect(dialog.getByLabel("配置名称")).toHaveValue("DeepSeek");
      await dialog.getByLabel("API 密钥").fill("sk-ds-e2e-token");
      await dialog.getByRole("button", { name: "保存配置" }).click();
      await expect(dialog).toHaveCount(0);
      await expect(page.getByRole("status")).toHaveText("配置已保存，已同步 2 个模型");
      await settleTransitions(page);
      await saveAcceptanceScreenshot(page, testInfo, `t060-deepseek-preset-synced-${scheme}.png`);

      // 2. 自定义 OpenAI Chat 展开高级区与 6 字段等宽核验。
      await page.getByRole("button", { name: "添加服务商" }).click();
      dialog = page.getByRole("dialog", { name: "添加服务商" });
      await selectCustomOption(page, "服务商", "自定义");
      await dialog.getByLabel("配置名称").fill("自建 OpenAI Chat");
      await selectCustomOption(page, "接口类型", "OpenAI Chat Completions");
      await dialog.getByLabel("Base URL").fill("https://relay.example.com");
      await dialog.getByRole("button", { name: /高级选项/ }).click();
      await expect(dialog.getByRole("switch", { name: "流式用量统计" })).toBeVisible();
      await settleTransitions(page);
      await assertSettingsControlWidths(dialog, { minFields: 6 });
      await saveAcceptanceScreenshot(page, testInfo, `t060-custom-openai-chat-advanced-${scheme}.png`);
      await dialog.getByRole("button", { name: "取消" }).click();

      // 3. 智谱无列模型预置。
      await page.getByRole("button", { name: "智谱" }).click();
      dialog = page.getByRole("dialog", { name: "添加服务商" });
      await expect(dialog.getByRole("button", { name: "同步模型" })).toHaveCount(0);
      await expect(dialog.getByRole("list", { name: "模型列表" })).toContainText("glm-5.4");
      await settleTransitions(page);
      await saveAcceptanceScreenshot(page, testInfo, `t060-zhipu-preset-no-listing-${scheme}.png`);
      await dialog.getByRole("button", { name: "取消" }).click();

      // 4. OpenAI 预设自动同步失败展示 role=alert。
      await page.getByRole("button", { name: "OpenAI" }).click();
      dialog = page.getByRole("dialog", { name: "添加服务商" });
      await dialog.getByLabel("API 密钥").fill("sk-openai-bad-key");
      await dialog.getByRole("button", { name: "保存配置" }).click();
      await expect(dialog).toHaveCount(0);
      await expect(page.getByRole("alert")).toContainText(
        "配置已保存，但模型同步失败：上游模型接口返回 401 未授权",
      );
      await settleTransitions(page);
      await saveAcceptanceScreenshot(page, testInfo, `t060-auto-sync-failed-${scheme}.png`);

      const commands = await readInvokedCommands(page);
      expect(commands.filter((cmd) => cmd === "refresh_provider_models")).toHaveLength(2);
      expectNoRuntimeErrors(errors);
    });

    test("T-110 安全与权限三分组、敏感路径恢复默认与工作区持久信任撤销（亮暗视觉与交互）", async ({
      page,
    }, testInfo) => {
      const errors = trackPageErrors(page);
      await installTauriMock(page, {
        platform: "windows",
        apiKeyConfigured: true,
        securityPolicy: {
          defaultMode: "auto_edit",
          protectedPaths: ["**/.env", "**/.env.*", "**/*.pem"],
          workspaceTrust: {
            "C:\\Users\\demo\\workspace-alpha": {
              commandPrefixes: [
                { shell: "gitBash", prefix: ["git", "status"] },
                { shell: "pwsh", prefix: ["cargo", "test"] },
              ],
              extraDirs: [
                { canonicalDir: "C:\\shared\\readonly-docs", access: "read" },
                { canonicalDir: "C:\\shared\\build-out", access: "write" },
              ],
              allowedTools: ["mcp_slack_post"],
            },
            "C:\\Users\\demo\\workspace-beta": {
              commandPrefixes: [],
              extraDirs: [],
              allowedTools: ["plugin_search"],
            },
          },
        },
      });

      await page.goto("/");
      await openSettingsTab(page, "安全与权限");
      await expect(page.getByRole("heading", { level: 1, name: "安全与权限" })).toBeVisible();

      const modeGroup = page.getByRole("group", { name: "默认权限模式" });
      const protectedGroup = page.getByRole("group", { name: "敏感文件保护" });
      const trustGroup = page.getByRole("group", { name: "工作区持久信任" });
      await expect(modeGroup).toBeVisible();
      await expect(protectedGroup).toBeVisible();
      await expect(trustGroup).toBeVisible();
      await expect(
        protectedGroup.getByText("任何权限模式下均禁止读写命中以下模式的文件，高危破坏性命令始终拦截。"),
      ).toBeVisible();

      const alphaRegion = trustGroup.getByRole("region", {
        name: "C:\\Users\\demo\\workspace-alpha",
      });
      await expect(alphaRegion.getByText("Git Bash")).toBeVisible();
      await expect(alphaRegion.getByText("git status")).toBeVisible();
      await expect(alphaRegion.getByText("PowerShell 7")).toBeVisible();
      await expect(alphaRegion.getByText("cargo test")).toBeVisible();
      await expect(alphaRegion.getByText("C:\\shared\\readonly-docs")).toBeVisible();
      await expect(alphaRegion.getByText("只读")).toBeVisible();
      await expect(alphaRegion.getByText("C:\\shared\\build-out")).toBeVisible();
      await expect(alphaRegion.getByText("读写")).toBeVisible();
      await expect(alphaRegion.getByText("mcp_slack_post")).toBeVisible();

      // 核对亮/暗画布表面、正文对比色与零卡片套卡片（分组外框仅有一层 shadow-card）。
      const expectedRaisedBg = scheme === "dark" ? "rgb(35, 40, 52)" : "rgb(255, 255, 255)";
      const expectedFg = scheme === "dark" ? "rgb(241, 243, 247)" : "rgb(24, 26, 31)";
      const visualAudit = await trustGroup.evaluate((groupEl) => {
        const card = groupEl.querySelector(".shadow-card");
        const nestedShadows = card ? card.querySelectorAll(".shadow-card").length : -1;
        const pathLabel = groupEl.querySelector("section span");
        return {
          cardBg: card ? window.getComputedStyle(card).backgroundColor : null,
          nestedShadows,
          textColor: pathLabel ? window.getComputedStyle(pathLabel).color : null,
        };
      });
      expect(visualAudit).toEqual({
        cardBg: expectedRaisedBg,
        nestedShadows: 0,
        textColor: expectedFg,
      });

      const securityMetrics = await assertSettingsControlWidths(page.getByRole("main"), {
        minFields: 0,
      });
      expect(securityMetrics.segmentedHeights.length).toBeGreaterThanOrEqual(1);
      await settleTransitions(page);
      await saveAcceptanceScreenshot(page, testInfo, `t110-settings-security-trust-${scheme}.png`);

      // 恢复默认 9 项敏感文件保护路径基线。
      const protectedList = protectedGroup.getByRole("list", { name: "敏感文件保护路径列表" });
      await expect(protectedList.getByRole("listitem")).toHaveCount(3);
      await protectedGroup.getByRole("button", { name: "恢复默认" }).click();
      await expect(protectedList.getByRole("listitem")).toHaveCount(9);

      // 单条撤销三类工作区信任项，再按工作区一键清空，验证全部走 revoke_workspace_trust。
      await alphaRegion.getByRole("button", { name: "撤销命令前缀 Git Bash git status" }).click();
      await expect(alphaRegion.getByText("git status")).toHaveCount(0);
      await alphaRegion
        .getByRole("button", { name: "撤销额外目录 C:\\shared\\readonly-docs" })
        .click();
      await expect(alphaRegion.getByText("C:\\shared\\readonly-docs")).toHaveCount(0);
      await alphaRegion.getByRole("button", { name: "撤销外部工具 mcp_slack_post" }).click();
      await expect(alphaRegion.getByText("mcp_slack_post")).toHaveCount(0);

      await alphaRegion.getByRole("button", { name: "清空" }).click();
      await expect(alphaRegion).toHaveCount(0);
      await trustGroup
        .getByRole("region", { name: "C:\\Users\\demo\\workspace-beta" })
        .getByRole("button", { name: "清空" })
        .click();
      await expect(trustGroup.getByText("暂无工作区持久信任")).toBeVisible();

      const calls = await readInvokedCalls(page);
      const savePolicyCalls = calls.filter((c) => c.cmd === "save_security_policy");
      expect(savePolicyCalls).toHaveLength(1);
      for (const call of savePolicyCalls) {
        const payload = (call.args as { input?: Record<string, unknown> })?.input;
        expect("workspaceTrust" in (payload ?? {})).toBe(false);
      }
      const revokeCalls = calls
        .filter((c) => c.cmd === "revoke_workspace_trust")
        .map((c) => (c.args as { input?: unknown })?.input);
      expect(revokeCalls).toEqual([
        {
          workspaceKey: "C:\\Users\\demo\\workspace-alpha",
          target: { kind: "command_prefix", shell: "gitBash", prefix: ["git", "status"] },
        },
        {
          workspaceKey: "C:\\Users\\demo\\workspace-alpha",
          target: { kind: "extra_dir", canonicalDir: "C:\\shared\\readonly-docs" },
        },
        {
          workspaceKey: "C:\\Users\\demo\\workspace-alpha",
          target: { kind: "tool", toolName: "mcp_slack_post" },
        },
        {
          workspaceKey: "C:\\Users\\demo\\workspace-alpha",
          target: { kind: "all" },
        },
        {
          workspaceKey: "C:\\Users\\demo\\workspace-beta",
          target: { kind: "all" },
        },
      ]);
      expectNoRuntimeErrors(errors);
    });
  });
}
