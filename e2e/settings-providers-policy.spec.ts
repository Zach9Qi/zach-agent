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

for (const scheme of ["light", "dark"] as const) {
  test.describe(`T-024 设置页多协议多配置、安全策略与输入舱模型切换（${scheme}）`, () => {
    test.use({ colorScheme: scheme });

    test("同协议多配置管理、/v1/models 同步保留自定义模型、安全策略持久化与 ModelSwitcher 浮层切换", async ({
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

      // 2. 通过浮层底部直达设置页。
      await page.getByRole("button", { name: "模型配置：deepseek-chat" }).click();
      await page.getByRole("button", { name: "管理连接与模型..." }).click();
      await expect(page.getByRole("heading", { level: 1, name: "设置" })).toBeVisible();
      await expect(page.getByText("高危命令拒绝基线", { exact: true })).toBeVisible();
      await expect(page.getByText("强制开启", { exact: true })).toBeVisible();
      await settle(page);
      await page.screenshot({
        path: testInfo.outputPath(`t024-settings-overview-${scheme}.png`),
        fullPage: true,
      });

      // 3. 展开第一个配置编辑态：同步模型并验证保留自定义模型、关键字筛选与保存。
      await page.getByRole("button", { name: "编辑" }).first().click();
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
        path: testInfo.outputPath(`t024-settings-profile-editor-${scheme}.png`),
        fullPage: true,
      });

      await page.getByRole("button", { name: "保存配置" }).click();
      await expect(page.getByText("连接配置已保存")).toBeVisible();

      // 4. 配置安全策略：修改内置工具默认动作、新增自定义规则、新增禁用路径并持久化保存。
      await page.getByLabel("写入文件（file_write）").selectOption("allow");
      await page.getByLabel("编辑文件（file_edit）").selectOption("deny");
      await page.getByRole("button", { name: "新增规则" }).click();
      await page.getByLabel("策略动作").selectOption("allow");
      await page.getByLabel("目标工具").selectOption("terminal_exec");
      await page.getByLabel("命令模式（可选）").fill("git status*");
      await page.getByLabel("规则说明").fill("允许只读 git status");
      await settle(page);
      await page.screenshot({
        path: testInfo.outputPath(`t024-settings-policy-editor-${scheme}.png`),
        fullPage: true,
      });

      await page.getByRole("button", { name: "应用规则" }).click();
      await page.getByLabel("新增禁用路径").fill("**/*.secret");
      await page.getByRole("button", { name: "添加", exact: true }).last().click();
      await expect(page.getByRole("list", { name: "禁用路径列表" })).toContainText("**/*.secret");

      await page.getByRole("button", { name: "保存安全策略" }).click();
      await expect(page.getByText(/安全策略已持久化保存/)).toBeVisible();
      await page.getByRole("button", { name: "保存安全策略" }).scrollIntoViewIfNeeded();
      await settle(page);
      await page.screenshot({
        path: testInfo.outputPath(`t024-settings-denied-paths-${scheme}.png`),
      });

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
