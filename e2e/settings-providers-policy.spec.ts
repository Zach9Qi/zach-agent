import { expect, test, type Locator } from "@playwright/test";

import {
  expectNoRuntimeErrors,
  getSidebar,
  openSettingsTab,
  selectCustomOption,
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
import { installTauriMock } from "./tauri-mock";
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
            "claude-sonnet-4-5": { contextWindow: 1_000_000, maxOutputTokens: 64_000, pricing: { inputPerMillion: 3, outputPerMillion: 15, cacheReadPerMillion: 0.3 }, supportsVision: true },
            "claude-3-7-sonnet": { contextWindow: 200_000, pricing: { inputPerMillion: 3, outputPerMillion: 15 }, supportsVision: true },
            "claude-opus-4-1": { contextWindow: 200_000, pricing: { inputPerMillion: 15, outputPerMillion: 75 }, supportsVision: true },
            "claude-custom-lab": { contextWindow: 200_000 },
          },
        },
        {
          id: "ant-relay",
          name: "Anthropic 企业中转",
          preset: "custom",
          protocol: "anthropic_messages",
          baseUrl: "https://relay.anthropic.example.com",
          custom: { protocol: "anthropic_messages", baseUrl: "https://relay.anthropic.example.com", authMode: "bearer" },
          maxOutputTokens: 8192,
          syncedModels: ["claude-sonnet-4-5"],
          customModels: [],
          supportsModelListing: true,
          apiKeyConfigured: false,
          modelOverrides: {},
          resolvedModels: { "claude-sonnet-4-5": { contextWindow: 1_000_000, pricing: { inputPerMillion: 3, outputPerMillion: 15 }, supportsVision: true } },
        },
        {
          id: "openai-chat-gw",
          name: "OpenAI Chat 网关",
          preset: "custom",
          protocol: "openai_chat_completions",
          baseUrl: "https://chat-gw.example.com",
          custom: { protocol: "openai_chat_completions", baseUrl: "https://chat-gw.example.com", includeUsage: true },
          maxOutputTokens: null,
          syncedModels: ["deepseek-chat", "qwen-max"],
          customModels: [],
          supportsModelListing: true,
          apiKeyConfigured: true,
          modelOverrides: {},
          resolvedModels: {
            "deepseek-chat": { contextWindow: 128_000, pricing: { inputPerMillion: 0.28, outputPerMillion: 0.42 }, supportsVision: false },
            "qwen-max": { contextWindow: 131_072, pricing: { inputPerMillion: 1.6, outputPerMillion: 6.4 }, supportsVision: false },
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
            "gpt-5": { contextWindow: 400_000, pricing: { inputPerMillion: 1.25, outputPerMillion: 10 }, supportsVision: true },
            "o4-mini": { contextWindow: 200_000, pricing: { inputPerMillion: 1.1, outputPerMillion: 4.4 }, supportsVision: true },
          },
        },
      ],
    },
    securityPolicy: {
      defaultMode: "auto_edit",
      protectedPaths: ["**/.env", "**/.env.*", "**/*.pem"],
      workspaceTrust: {
        "C:\\Users\\demo\\workspace-alpha": {
          commandPrefixes: [{ shell: "gitBash", prefix: ["git", "status"] }, { shell: "pwsh", prefix: ["cargo", "test"] }],
          extraDirs: [{ canonicalDir: "C:\\shared\\readonly-docs", access: "read" }, { canonicalDir: "C:\\shared\\build-out", access: "write" }],
          allowedTools: ["mcp_slack_post"],
          contentTrust: "trusted",
        },
        "C:\\Users\\demo\\workspace-beta": { commandPrefixes: [], extraDirs: [], allowedTools: ["plugin_search"] },
      },
    },
    promptAssets: {
      workspaceRoot: "C:\\Users\\demo\\workspace-alpha",
      workspaceTrusted: true,
      rules: [
        { id: "ts-strict", title: "TS 严格类型规范", description: "禁止隐式 any", enabled: true, scope: "global", readonly: false, sourcePath: "rules/ts-strict.md", paths: ["src/**/*.ts"], body: "No any." },
        { id: "workspace-agents", title: "AGENTS.md 仓库规范", description: "工作区协作规则", enabled: true, scope: "workspace", readonly: true, sourcePath: "AGENTS.md", paths: [], body: "Run gate." },
      ],
      skills: [
        { id: "release-notes", name: "release-notes", displayName: "发布说明整理", description: "整理变更日志与门禁清单", scope: "global", readonly: false, sourcePath: "skills/release-notes/SKILL.md", domains: ["docs"], invocation: "auto", requiredTools: [], missingTools: [], contextMode: "inline" },
        { id: "repo-audit", name: "repo-audit", displayName: "仓库安全审计", description: "检查敏感路径与权限边界", scope: "workspace", readonly: true, sourcePath: ".agents/skills/repo-audit/SKILL.md", domains: ["security"], invocation: "manual_only", requiredTools: ["terminal_exec"], missingTools: ["terminal_exec"], contextMode: "inline" },
      ],
      templates: [
        { id: "review", title: "代码审查", description: "检查改动正确性与边界条件", scope: "global", readonly: false, sourcePath: "templates/review.md", args: [{ name: "scope", label: "范围", defaultValue: "src/", required: true }], body: "请围绕 {{scope}} 审查：{{input}}" },
        { id: "release-check", title: "发布检查单", description: "仓库标准发布核对模板", scope: "workspace", readonly: true, sourcePath: ".agents/templates/release-check.md", args: [{ name: "version", required: true }], body: "Verify {{version}}: {{input}}" },
      ],
    },
  };
}

async function expectRaisedCardSurface(
  group: Locator,
  textSelector: string,
  expectedBg: string,
  expectedFg: string,
): Promise<void> {
  const audit = await group.evaluate((groupEl, sel) => {
    const card = groupEl.querySelector("[data-settings-section-header]")?.nextElementSibling ?? null;
    const cardStyle = card ? window.getComputedStyle(card) : null;
    const nestedShadows = card
      ? Array.from(card.querySelectorAll("*")).filter((el) => window.getComputedStyle(el).boxShadow !== "none").length
      : -1;
    const textEl = groupEl.querySelector(sel);
    return {
      cardBg: cardStyle?.backgroundColor ?? null,
      cardHasShadow: Boolean(cardStyle && cardStyle.boxShadow !== "none"),
      nestedShadows,
      textColor: textEl ? window.getComputedStyle(textEl).color : null,
    };
  }, textSelector);
  expect(audit).toEqual({ cardBg: expectedBg, cardHasShadow: true, nestedShadows: 0, textColor: expectedFg });
}

for (const scheme of DUAL_SCHEMES) {
  test.describe(`独立设置页、几何等宽与亮暗视觉锚点（${scheme}）`, () => {
    test.use({ colorScheme: scheme });

    test("ModelSwitcher、模型广场双列、厂商图标、指令与技能及安全卡片亮暗视觉锚点", async ({
      page,
    }, testInfo) => {
      const errors = trackPageErrors(page);
      await installTauriMock(page, createMultiProviderMockOptions());

      await page.goto("/");
      await assertSidebarWidth(getSidebar(page), 220);

      // 1. ModelSwitcher 固定高度分栏浮层几何、无等宽字体与高度零抖动。
      await page.getByRole("button", { name: "模型配置：claude-sonnet-4-5 · 高" }).click();
      const switcherDialog = page.getByRole("dialog", { name: "切换模型" });
      await expect(switcherDialog).toBeVisible();
      const switcherNav = switcherDialog.getByRole("navigation", { name: "模型分类与服务商" });
      const favTabBox = await switcherNav.getByRole("button", { name: /^收藏/ }).boundingBox();
      const recentTabBox = await switcherNav.getByRole("button", { name: /^最近使用/ }).boundingBox();
      expect(favTabBox && recentTabBox && favTabBox.y < recentTabBox.y).toBe(true);
      const initialBox = await switcherDialog.boundingBox();
      expect(initialBox?.height ?? 999).toBeLessThanOrEqual(382);
      const plazaBtnBox = await switcherDialog.getByRole("button", { name: "前往模型广场" }).boundingBox();
      const closeBtnBox = await switcherDialog.getByRole("button", { name: "关闭模型切换面板" }).boundingBox();
      expect(plazaBtnBox && closeBtnBox).toBeTruthy();
      if (plazaBtnBox && closeBtnBox) {
        expect(Math.abs(plazaBtnBox.y - closeBtnBox.y)).toBeLessThanOrEqual(2);
        expect(plazaBtnBox.x).toBeLessThan(closeBtnBox.x);
      }

      const modelFontFamily = await switcherDialog
        .getByRole("button", { name: "claude-sonnet-4-5", exact: true })
        .evaluate((el) => window.getComputedStyle(el).fontFamily.toLowerCase());
      expect(modelFontFamily).not.toMatch(/mono|consolas|menlo|cascadia/);

      const thinkingSwitch = switcherDialog.getByRole("switch", { name: "思考" });
      await expect(thinkingSwitch).toHaveAttribute("aria-checked", "true");
      await thinkingSwitch.click();
      await expect(thinkingSwitch).toHaveAttribute("aria-checked", "false");
      const collapsedBox = await switcherDialog.boundingBox();
      expect(Math.abs((collapsedBox?.height ?? 0) - (initialBox?.height ?? 0))).toBeLessThanOrEqual(1);
      await thinkingSwitch.click();
      await expect(
        switcherDialog.getByRole("radiogroup", { name: "思考强度" }).getByRole("radio", { name: "高", exact: true }),
      ).toHaveAttribute("aria-checked", "true");
      const afterEffortBox = await switcherDialog.boundingBox();
      expect(Math.abs((afterEffortBox?.height ?? 0) - (initialBox?.height ?? 0))).toBeLessThanOrEqual(1);
      await settleTransitions(page);
      await saveAcceptanceScreenshot(page, testInfo, `t063-model-switcher-${scheme}.png`);

      // 2. 模型广场：双列卡片几何、待测列表限高滚动与 8 厂商图标 currentColor 亮暗响应。
      await switcherDialog.getByRole("button", { name: "前往模型广场" }).click();
      await expect(page.getByRole("navigation", { name: "侧栏" })).toHaveCount(0);
      await assertSidebarWidth(page.getByRole("navigation", { name: "设置导航" }), 220);
      await expect(page.getByRole("heading", { level: 1, name: "模型广场" })).toBeVisible();

      const antCard = page.getByRole("article", { name: "Anthropic 官方" });
      const relayCard = page.getByRole("article", { name: "Anthropic 企业中转" });
      const antCardBox = await antCard.boundingBox();
      const relayCardBox = await relayCard.boundingBox();
      expect(antCardBox && relayCardBox).toBeTruthy();
      if (antCardBox && relayCardBox) {
        expect(relayCardBox.x).toBeGreaterThan(antCardBox.x + 100);
        expect(Math.abs(relayCardBox.y - antCardBox.y)).toBeLessThanOrEqual(2);
      }

      const quickAddHeading = page.getByRole("heading", { level: 2, name: "快速添加" });
      const testRegion = page.getByRole("region", { name: "模型测试" });
      const [addedBox, quickAddBox, defaultBox, testRegionBox] = await Promise.all([
        page.getByRole("heading", { level: 2, name: "已添加服务商" }).boundingBox(),
        quickAddHeading.boundingBox(),
        page.getByRole("group", { name: "默认模型与思考" }).boundingBox(),
        testRegion.boundingBox(),
      ]);
      expect(Boolean(addedBox && quickAddBox && defaultBox && testRegionBox && quickAddBox.y > addedBox.y && defaultBox.y > quickAddBox.y && testRegionBox.y > defaultBox.y)).toBe(true);
      await assertSettingsControlWidths(page.getByRole("main"), { minFields: 1 });
      await saveAcceptanceScreenshot(page, testInfo, `t063-model-plaza-all-${scheme}.png`);

      const testModelList = testRegion.getByRole("list", { name: "待测模型列表" });
      const scrollMetrics = await testModelList.evaluate((el) => ({
        clientHeight: el.clientHeight,
        scrollHeight: el.scrollHeight,
      }));
      expect(scrollMetrics.clientHeight).toBeLessThanOrEqual(302);
      expect(scrollMetrics.scrollHeight).toBeGreaterThan(scrollMetrics.clientHeight);

      const quickAdd = quickAddHeading.locator("xpath=following-sibling::div[1]");
      const expectedFg = scheme === "light" ? "rgb(24, 26, 31)" : "rgb(241, 243, 247)";
      const logoScopes = [
        ["anthropic", antCard],
        ["openai", page.getByRole("article", { name: "OpenAI Responses" })],
        ...(["deepseek", "openrouter", "moonshot", "zhipu", "dashscope", "custom"] as const).map(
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
      await expect(antCard.locator('svg[data-provider-icon="anthropic"] path').first()).toHaveAttribute("fill", /#d97757/i);
      await saveAcceptanceScreenshot(page, testInfo, `t066-provider-logos-${scheme}.png`);

      const forced = scheme === "light" ? "dark" : "light";
      const forcedFg = forced === "light" ? "rgb(24, 26, 31)" : "rgb(241, 243, 247)";
      await page.evaluate((theme) => {
        document.documentElement.dataset.theme = theme;
      }, forced);
      const openRouterLogo = quickAdd.locator('svg[data-provider-icon="openrouter"]');
      await expect(openRouterLogo).toHaveCSS("color", forcedFg);
      await page.evaluate(() => {
        delete document.documentElement.dataset.theme;
      });
      await expect(openRouterLogo).toHaveCSS("color", expectedFg);

      // 3. 通用 Tab：主题缩略图亮/暗底色与控件等宽。
      await page.getByRole("tab", { name: "通用" }).click();
      await expect(page.locator("select")).toHaveCount(0);
      const themeGroup = page.getByRole("radiogroup", { name: "主题外观" });
      const previewBgs = await themeGroup.evaluate((el) => {
        const lightSurface = el.querySelector('[data-theme-preview="light"]');
        const darkSurface = el.querySelector('[data-theme-preview="dark"]');
        return {
          light: lightSurface ? window.getComputedStyle(lightSurface).backgroundColor : null,
          dark: darkSurface ? window.getComputedStyle(darkSurface).backgroundColor : null,
        };
      });
      expect(previewBgs).toEqual({ light: "rgb(250, 251, 253)", dark: "rgb(22, 25, 32)" });
      await assertSettingsControlWidths(page.getByRole("main"), { minFields: 0 });
      await settleTransitions(page);
      await saveAcceptanceScreenshot(page, testInfo, `t062-settings-general-${scheme}.png`);

      // 4. 安全与权限 Tab：亮/暗抬起表面色、单层阴影（零卡片套卡片）与分段控件高度。
      await page.getByRole("tab", { name: "安全与权限" }).click();
      const trustGroup = page.getByRole("group", { name: "工作区持久信任" });
      await expect(trustGroup).toBeVisible();
      const expectedRaisedBg = scheme === "dark" ? "rgb(35, 40, 52)" : "rgb(255, 255, 255)";
      await expectRaisedCardSurface(trustGroup, "section span", expectedRaisedBg, expectedFg);
      const securityMetrics = await assertSettingsControlWidths(page.getByRole("main"), { minFields: 0 });
      expect(securityMetrics.segmentedHeights.length).toBeGreaterThanOrEqual(1);
      await settleTransitions(page);
      await saveAcceptanceScreenshot(page, testInfo, `t110-settings-security-trust-${scheme}.png`);

      // 5. 指令与技能 Tab：4 子视图切换、控件宽度等高对齐、零嵌套阴影与亮/暗双模式截图。
      await page.getByRole("tab", { name: "指令与技能" }).click();
      const subTabs = page.getByRole("radiogroup", { name: "指令与技能视图" });
      await expect(subTabs.getByRole("radio")).toHaveCount(4);
      await assertSettingsControlWidths(page.getByRole("main"), { minFields: 1 });
      await settleTransitions(page);
      await saveAcceptanceScreenshot(page, testInfo, `t162-settings-prompts-presets-${scheme}.png`);

      await subTabs.getByRole("radio", { name: "规则" }).click();
      await assertSettingsControlWidths(page.getByRole("main"), { minFields: 0 });

      await subTabs.getByRole("radio", { name: "技能" }).click();
      const skillsGroup = page.getByRole("group", { name: "全局技能" });
      await expect(skillsGroup).toBeVisible();
      await expect(page.getByText("发布说明整理")).toBeVisible();
      await expect(page.getByText("仓库安全审计")).toBeVisible();
      await expectRaisedCardSurface(skillsGroup, "li span", expectedRaisedBg, expectedFg);
      await assertSettingsControlWidths(page.getByRole("main"), { minFields: 0 });
      await settleTransitions(page);
      await saveAcceptanceScreenshot(page, testInfo, `t162-settings-prompts-skills-${scheme}.png`);

      await subTabs.getByRole("radio", { name: "快捷模板" }).click();
      await expect(page.getByRole("group", { name: "全局快捷模板" })).toBeVisible();
      await expect(page.getByText("代码审查")).toBeVisible();
      await expect(page.getByText("发布检查单")).toBeVisible();
      await assertSettingsControlWidths(page.getByRole("main"), { minFields: 0 });
      await settleTransitions(page);
      await saveAcceptanceScreenshot(page, testInfo, `t162-settings-prompts-templates-${scheme}.png`);

      expectNoRuntimeErrors(errors);
    });

    if (shouldRunFunctionalScheme(scheme)) {
      test("模型广场与模板编辑弹窗控件等宽、FieldCluster 与六输入覆写网格防重叠", async ({
        page,
      }, testInfo) => {
        const errors = trackPageErrors(page);
        await installTauriMock(page, createMultiProviderMockOptions());

        await page.goto("/");
        await openSettingsTab(page, "模型广场");

        // 1. 编辑预设弹窗：FieldCluster 等宽不溢出 + 六输入覆写网格零重叠。
        await page.getByRole("button", { name: "编辑 Anthropic 官方" }).click();
        const profileDialog = page.getByRole("dialog", { name: "编辑服务商：Anthropic 官方" });
        await profileDialog.getByRole("button", { name: /高级选项/ }).click();
        const modelList = profileDialog.getByRole("list", { name: "模型列表" });
        await settleTransitions(page);
        await expect(profileDialog.getByText(/首选模型/)).toHaveCount(0);
        await assertSettingsControlWidths(profileDialog, { minFields: 4 });
        const clusterMetrics = await profileDialog.evaluate((dialogEl) => {
          const clusters = [...dialogEl.querySelectorAll('div[data-control-width="field"]')].filter((el) => {
            const rect = el.getBoundingClientRect();
            return rect.width > 0 && rect.height > 0;
          });
          return clusters.map((cluster) => {
            const input = cluster.querySelector("input");
            const button = cluster.querySelector("button");
            if (!input || !button) throw new Error("FieldCluster 缺少 input 或 button 子控件");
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

        await profileDialog.getByRole("button", { name: /^设置模型 claude-sonnet-4-5 覆写/ }).click();
        await expect(profileDialog.getByLabel("输入单价 ($/1M)")).toBeVisible();
        const subrowMetrics = await modelList.evaluate((listEl) => {
          const labels = ["上下文窗口", "输出 Token 上限", "输入单价 ($/1M)", "输出单价 ($/1M)", "缓存读 ($/1M)", "缓存写 ($/1M)"];
          const rects = labels.map((labelText) => {
            const label = Array.from(listEl.querySelectorAll("label")).find((el) => el.textContent?.trim() === labelText);
            const inputId = label?.getAttribute("for");
            const input = inputId ? document.getElementById(inputId) : null;
            if (!input) throw new Error(`未找到模型覆写输入框：${labelText}`);
            const rect = input.getBoundingClientRect();
            return { label: labelText, left: rect.left, right: rect.right, top: rect.top, bottom: rect.bottom, width: rect.width };
          });
          return { listOverflow: listEl.scrollWidth - listEl.clientWidth, listRight: listEl.getBoundingClientRect().right, rects };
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
            const overlaps = a.left < b.right - 1 && a.right > b.left + 1 && a.top < b.bottom - 1 && a.bottom > b.top + 1;
            expect(overlaps, `${a.label} 与 ${b.label} 发生重叠`).toBe(false);
          }
        }
        await settleTransitions(page);
        await saveAcceptanceScreenshot(page, testInfo, `t097-model-override-subrow-${scheme}.png`);
        await profileDialog.getByRole("button", { name: "完成" }).click();
        await profileDialog.getByRole("button", { name: "取消" }).click();
        await expect(profileDialog).toHaveCount(0);

        // 2. 新建自定义 OpenAI Chat 展开高级区：校验 6 个字段控件等宽对齐。
        await page.getByRole("button", { name: "添加服务商" }).click();
        const addDialog = page.getByRole("dialog", { name: "添加服务商" });
        await selectCustomOption(page, "服务商", "自定义");
        await selectCustomOption(page, "接口类型", "OpenAI Chat Completions");
        await addDialog.getByRole("button", { name: /高级选项/ }).click();
        await settleTransitions(page);
        await assertSettingsControlWidths(addDialog, { minFields: 6 });
        await saveAcceptanceScreenshot(page, testInfo, `t060-custom-openai-chat-advanced-${scheme}.png`);
        await addDialog.getByRole("button", { name: "取消" }).click();

        // 3. 删除确认弹窗默认焦点安全（落于取消按钮），且无当前使用耦合文案。
        await page.getByRole("button", { name: "删除 Anthropic 企业中转" }).click();
        const deleteDialog = page.getByRole("dialog", { name: "删除服务商" });
        await expect(deleteDialog.getByRole("button", { name: "取消" })).toBeFocused();
        await expect(deleteDialog.getByText(/当前正在使用/)).toHaveCount(0);
        await settleTransitions(page);
        await saveAcceptanceScreenshot(page, testInfo, `t029-settings-delete-confirm-${scheme}.png`);
        await deleteDialog.getByRole("button", { name: "取消" }).click();
        await expect(deleteDialog).toHaveCount(0);

        // 4. 默认模型与思考 Portal 浮层控件等宽与视觉锚点。
        const defaultGroup = page.getByRole("group", { name: "默认模型与思考" });
        await defaultGroup.getByRole("radiogroup", { name: "默认模型" }).getByRole("radio", { name: "指定模型" }).click();
        const pickerBtn = defaultGroup.getByRole("combobox", { name: "指定模型" });
        await assertSettingsControlWidths(page.getByRole("main"), { minFields: 2 });
        await pickerBtn.click();
        const listbox = page.getByRole("listbox", { name: "可选默认模型" });
        await expect(listbox.getByRole("group", { name: /Anthropic 官方/ }).getByRole("option", { name: /claude-sonnet-4-5/ })).toContainText("Anthropic 官方");
        await page.getByRole("searchbox", { name: "搜索默认模型" }).fill("claude-3-7");
        await settleTransitions(page);
        await saveAcceptanceScreenshot(page, testInfo, `t148-default-model-popover-${scheme}.png`);
        await page.keyboard.press("Escape");
        await page.keyboard.press("Escape");

        // 5. 指令与技能 -> 快捷模板编辑弹窗控件等宽与即时预览几何校验。
        await page.getByRole("tab", { name: "指令与技能" }).click();
        await page.getByRole("radiogroup", { name: "指令与技能视图" }).getByRole("radio", { name: "快捷模板" }).click();
        await page.getByRole("button", { name: "编辑" }).first().click();
        const tplDialog = page.getByRole("dialog", { name: /编辑快捷模板/ });
        await expect(tplDialog.getByLabel("模板展开预览结果")).toContainText("src/");
        await assertSettingsControlWidths(tplDialog, { minFields: 3 });
        await settleTransitions(page);
        await saveAcceptanceScreenshot(page, testInfo, `t162-template-dialog-${scheme}.png`);
        await tplDialog.getByRole("button", { name: "取消" }).click();

        expectNoRuntimeErrors(errors);
      });

      test("输入框 140px 滚动态与 880×560 最小窗口弹层和弹窗几何不变量", async ({
        page,
      }, testInfo) => {
        const errors = trackPageErrors(page);
        await installTauriMock(page, createMultiProviderMockOptions());

        await page.goto("/");
        const composer = page.getByLabel("输入消息");
        const emptyMetrics = await composer.evaluate((el) => ({ clientHeight: el.clientHeight, scrollHeight: el.scrollHeight }));
        expect(emptyMetrics.clientHeight).toBeLessThanOrEqual(48);

        const multiLines = Array.from({ length: 12 }, (_, idx) => `第 ${idx + 1} 行多行需求输入测试内容`).join("\n");
        await composer.fill(multiLines);
        const overflowMetrics = await composer.evaluate((el) => ({ clientHeight: el.clientHeight, scrollHeight: el.scrollHeight }));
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
        const minWindowComposer = await composer.evaluate((el) => ({ clientHeight: el.clientHeight, scrollHeight: el.scrollHeight }));
        expect(minWindowComposer.clientHeight).toBeLessThanOrEqual(125);
        expect(minWindowComposer.scrollHeight).toBeGreaterThan(minWindowComposer.clientHeight);
        await composer.fill("");

        await page.getByRole("button", { name: "新建会话" }).click();
        await expect(page.getByRole("heading", { level: 1, name: "开始新对话" })).toBeVisible();
        await expect(page.locator("[data-composer-dock]")).toBeVisible();
        await assertChatLayoutInvariants(page);
        await settleTransitions(page);
        await saveAcceptanceScreenshot(page, testInfo, `t063-chat-empty-${scheme}.png`);

        const minBannerBox = await page.getByRole("banner").boundingBox();
        const minSheetBox = await page.locator("[data-canvas-sheet]").boundingBox();
        expect(minBannerBox && minSheetBox).toBeTruthy();

        await page.getByRole("button", { name: /模型配置/ }).click();
        const minModelBox = await page.getByRole("dialog", { name: "切换模型" }).boundingBox();
        expect(minModelBox).not.toBeNull();
        if (minModelBox && minBannerBox && minSheetBox) {
          expect(minModelBox.y).toBeGreaterThanOrEqual(minSheetBox.y);
          expect(minModelBox.y).toBeGreaterThanOrEqual(minBannerBox.y + minBannerBox.height - 1);
        }
        await page.keyboard.press("Escape");

        await page.getByRole("button", { name: "绑定会话工作区" }).click();
        const minWsBox = await page.getByRole("dialog", { name: "会话工作区" }).boundingBox();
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
  });
}
