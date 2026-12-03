import { expect, test } from "@playwright/test";
import type { Page } from "@playwright/test";

import { installTauriMock, readInvokedCalls, readInvokedCommands } from "./tauri-mock";

async function settle(page: Page): Promise<void> {
  await page.evaluate(() =>
    Promise.all(
      document
        .getAnimations()
        .filter((animation) => animation instanceof CSSTransition)
        .map((animation) => animation.finished),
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
          profiles: [
            {
              id: "ant-main",
              name: "Anthropic 官方",
              protocol: "anthropic_messages",
              baseUrl: "https://api.anthropic.com",
              anthropic: { authMode: "api_key" },
              syncedModels: ["claude-sonnet-4-5", "claude-3-7-sonnet"],
              customModels: ["claude-custom-lab"],
              apiKeyConfigured: true,
            },
            {
              id: "ant-relay",
              name: "Anthropic 企业中转",
              protocol: "anthropic_messages",
              baseUrl: "https://relay.anthropic.example.com",
              anthropic: { authMode: "bearer" },
              syncedModels: ["claude-sonnet-4-5"],
              customModels: [],
              apiKeyConfigured: false,
            },
            {
              id: "openai-chat-gw",
              name: "OpenAI Chat 网关",
              protocol: "openai_chat_completions",
              baseUrl: "https://chat-gw.example.com",
              openaiChat: {
                systemRole: "system",
                maxTokensParam: "max_tokens",
                includeUsage: true,
              },
              syncedModels: ["deepseek-chat", "qwen-max"],
              customModels: [],
              apiKeyConfigured: true,
            },
            {
              id: "openai-resp-main",
              name: "OpenAI Responses",
              protocol: "openai_responses",
              baseUrl: "https://api.openai.com",
              syncedModels: ["gpt-5"],
              customModels: ["o4-mini"],
              apiKeyConfigured: true,
            },
          ],
        },
        syncModelsResponse: ["claude-sonnet-4-5", "claude-opus-4-1", "claude-haiku-3-5"],
      });

      await page.goto("/");

      // 1. 输入舱左下角 ModelSwitcher 浮层按 Profile 分组并切换全局激活模型。
      const switcherTrigger = page.getByRole("button", { name: "模型配置：claude-sonnet-4-5" });
      await expect(switcherTrigger).toBeVisible();
      await switcherTrigger.click();

      const switcherDialog = page.getByRole("dialog", { name: "切换模型" });
      await expect(switcherDialog).toBeVisible();
      await expect(switcherDialog).toContainText("Anthropic 官方 · Anthropic");
      await expect(switcherDialog).toContainText("Anthropic 企业中转 · Anthropic");
      await expect(switcherDialog).toContainText("OpenAI Chat 网关 · OpenAI Chat");
      await expect(switcherDialog).toContainText("OpenAI Responses · OpenAI Responses");
      await expect(switcherDialog.getByText("未配密钥")).toBeVisible();
      await settle(page);
      await page.screenshot({ path: testInfo.outputPath(`t024-model-switcher-${scheme}.png`) });

      await switcherDialog.getByRole("button", { name: "deepseek-chat" }).click();
      await expect(switcherDialog).toBeHidden();
      await expect(
        page.getByRole("button", { name: "模型配置：deepseek-chat" }),
      ).toBeVisible();

      // 2. 通过浮层底部直达独立设置全页“模型与连接”Tab，聊天侧栏隐藏。
      await page.getByRole("button", { name: "模型配置：deepseek-chat" }).click();
      await page.getByRole("button", { name: "管理连接与模型..." }).click();
      await expect(page.getByRole("navigation", { name: "侧栏" })).toHaveCount(0);
      await expect(page.getByRole("navigation", { name: "设置导航" })).toBeVisible();
      await expect(page.getByRole("heading", { level: 1, name: "模型与连接" })).toBeVisible();
      await settle(page);
      await page.screenshot({
        path: testInfo.outputPath(`t028-settings-providers-${scheme}.png`),
      });

      // 2b. 切到“通用”Tab 并展开自定义 Select 核验样式（全页零原生 <select>）。
      await expect(page.locator("select")).toHaveCount(0);
      await page.getByRole("tab", { name: "通用" }).click();
      await expect(page.getByRole("heading", { level: 1, name: "通用" })).toBeVisible();
      await page.getByRole("combobox", { name: "主题外观" }).click();
      await expect(page.getByRole("listbox")).toBeVisible();
      await settle(page);
      await page.screenshot({
        path: testInfo.outputPath(`t028-custom-select-${scheme}.png`),
      });
      await page.keyboard.press("Escape");
      await expect(page.getByRole("listbox")).toHaveCount(0);

      // 3. 切回“模型与连接”Tab 展开第一个配置编辑态：同步模型并验证保留自定义模型、关键字筛选与保存。
      await page.getByRole("tab", { name: "模型与连接" }).click();
      await page.getByRole("button", { name: "编辑 Anthropic 官方" }).click();
      await page.getByRole("button", { name: "同步模型" }).click();
      const modelList = page.getByRole("list", { name: "模型列表" });
      await expect(modelList.getByText("claude-opus-4-1")).toBeVisible();
      await expect(modelList.getByText("claude-custom-lab")).toBeVisible();

      const filterInput = page.getByLabel("筛选可用模型");
      await filterInput.fill("opus");
      await expect(modelList.getByText("claude-opus-4-1")).toBeVisible();
      await expect(modelList.getByText("claude-custom-lab")).toHaveCount(0);
      await filterInput.fill("");
      await settle(page);
      await page.screenshot({
        path: testInfo.outputPath(`t028-settings-profile-editor-${scheme}.png`),
      });

      await page.getByRole("button", { name: "保存配置" }).click();
      await expect(page.getByText("连接配置已保存")).toBeVisible();

      // 4. 切到“安全与权限”Tab：验证高危基线，使用自定义 Select 修改默认权限、新增规则、新增禁用路径并保存。
      await page.getByRole("tab", { name: "安全与权限" }).click();
      await expect(page.getByRole("heading", { level: 1, name: "安全与权限" })).toBeVisible();
      await expect(page.getByText("高危命令拒绝基线", { exact: true })).toBeVisible();
      await expect(page.getByText("强制开启", { exact: true })).toBeVisible();

      await selectCustomOption(page, "写入文件（file_write）", "允许（工作区内）");
      await selectCustomOption(page, "编辑文件（file_edit）", "一律拒绝");
      await page.getByRole("button", { name: "新增规则" }).click();
      await selectCustomOption(page, "策略动作", "允许（allow）");
      await selectCustomOption(page, "目标工具", "terminal_exec（受控终端）");
      await page.getByLabel("命令模式（可选）").fill("git status*");
      await page.getByLabel("规则说明").fill("允许只读 git status");
      await settle(page);
      await page.screenshot({
        path: testInfo.outputPath(`t028-settings-security-editor-${scheme}.png`),
      });

      await page.getByRole("button", { name: "应用规则" }).click();
      await page.getByLabel("新增禁用路径").fill("**/*.secret");
      await page.getByRole("button", { name: "添加", exact: true }).click();
      await expect(page.getByRole("list", { name: "禁用路径列表" })).toContainText("**/*.secret");

      await page.getByRole("button", { name: "保存安全策略" }).click();
      await expect(page.getByText(/安全策略已持久化保存/)).toBeVisible();

      // 5. 跨分类实时搜索设置项 + 空结果态验证。
      const searchBox = page.getByRole("searchbox", { name: "搜索设置" });
      await searchBox.fill("terminal_exec");
      await expect(page.getByRole("banner")).toContainText("搜索结果");
      await expect(page.getByRole("heading", { level: 1, name: "搜索结果" })).toBeVisible();
      await expect(page.getByRole("combobox", { name: "受控终端（terminal_exec）" })).toBeVisible();
      await settle(page);
      await page.screenshot({
        path: testInfo.outputPath(`t028-settings-search-${scheme}.png`),
      });

      await searchBox.fill("不存在的设置项xyz");
      await expect(page.getByRole("heading", { level: 2, name: "未找到匹配的设置项" })).toBeVisible();
      await settle(page);
      await page.screenshot({
        path: testInfo.outputPath(`t028-settings-search-empty-${scheme}.png`),
      });
      await page.getByRole("button", { name: "清除搜索" }).click();
      await expect(searchBox).toHaveValue("");
      await expect(page.getByRole("heading", { level: 1, name: "安全与权限" })).toBeVisible();

      // 6. 切到“关于”Tab 并截图核验后返回对话。
      await page.getByRole("tab", { name: "关于" }).click();
      await expect(page.getByRole("heading", { level: 1, name: "关于" })).toBeVisible();
      await settle(page);
      await page.screenshot({
        path: testInfo.outputPath(`t028-settings-about-${scheme}.png`),
      });
      await page.getByRole("button", { name: "返回对话" }).click();
      await expect(page.getByRole("navigation", { name: "侧栏" })).toBeVisible();

      // 校验核心 IPC 命令均按契约触发，且 save_security_policy 绝不携带 enableHighRiskCommandBaseline。
      const commands = await readInvokedCommands(page);
      expect(commands).toContain("get_runtime_status");
      expect(commands).toContain("get_security_policy");
      expect(commands).toContain("set_active_model");
      expect(commands).toContain("sync_provider_models");
      expect(commands).toContain("save_provider_profile");
      expect(commands).toContain("save_security_policy");

      const calls = await readInvokedCalls(page);
      const savePolicyCall = calls.find((c) => c.cmd === "save_security_policy");
      expect(savePolicyCall).toBeDefined();
      const policyPayload = (savePolicyCall?.args as { input?: Record<string, unknown> })?.input;
      expect(policyPayload).toBeDefined();
      expect("enableHighRiskCommandBaseline" in (policyPayload ?? {})).toBe(false);

      expect(errors.pageErrors).toEqual([]);
      expect(errors.consoleErrors).toEqual([]);
    });
  });
}
