import { expect, test } from "@playwright/test";
import type { Page } from "@playwright/test";

import {
  emitMockEvent,
  finishMockRun,
  installTauriMock,
  readInvokedCalls,
  readInvokedCommands,
} from "./tauri-mock";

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

async function selectCustomOption(page: Page, label: string, optionLabel: string): Promise<void> {
  await page.getByRole("combobox", { name: label }).click();
  await page.getByRole("listbox").getByRole("option", { name: optionLabel, exact: true }).click();
}

test.describe("桌面双栏工作台端到端冒烟路径", () => {
  test.use({ colorScheme: "light" });

  test("首次启动未配置任何服务商时默认完全为空，可经前往设置进入模型广场快速接入", async ({
    page,
  }) => {
    const errors = trackPageErrors(page);
    await installTauriMock(page, { platform: "windows" });

    await page.goto("/");

    await expect(page.getByRole("heading", { level: 1, name: "尚未配置模型连接" })).toBeVisible();
    await expect(page.getByText("添加一个模型服务商即可开始对话")).toBeVisible();
    const switcher = page.getByRole("button", { name: "模型配置：未配置模型" });
    await expect(switcher).toBeVisible();

    await switcher.click();
    const switcherDialog = page.getByRole("dialog", { name: "切换模型" });
    await expect(switcherDialog.getByText("尚未添加服务商，请前往模型广场配置。")).toBeVisible();
    await switcherDialog.getByRole("button", { name: "关闭模型切换面板" }).click();

    await page.getByRole("button", { name: "前往设置" }).click();
    await expect(page.getByRole("heading", { level: 1, name: "模型广场" })).toBeVisible();
    await expect(page.locator("[data-provider-card]")).toHaveCount(0);

    const quickGrid = page.getByLabel("快速接入服务商");
    await expect(quickGrid).toBeVisible();
    await quickGrid.getByRole("button", { name: "DeepSeek" }).click();

    const addDialog = page.getByRole("dialog", { name: "添加服务商" });
    await expect(addDialog).toBeVisible();
    await expect(addDialog.getByLabel("配置名称")).toHaveValue("DeepSeek");
    await expect(addDialog.getByLabel("API 密钥")).toHaveValue("");
    await addDialog.getByRole("button", { name: "关闭对话框" }).click();

    expect(errors.pageErrors).toEqual([]);
    expect(errors.consoleErrors).toEqual([]);
  });

  test("Windows 桌面端渲染通顶双栏、未实现占位已隐藏、窗口三键与语义 Token 样式", async ({ page }) => {
    const errors = trackPageErrors(page);
    await installTauriMock(page, {
      platform: "windows",
      apiKeyConfigured: false,
    });

    await page.goto("/");

    const sidebar = page.getByRole("navigation", { name: "侧栏" });
    const banner = page.getByRole("banner");
    const main = page.getByRole("main");

    await expect(sidebar).toBeVisible({ timeout: 5_000 });
    await expect(banner).toBeVisible({ timeout: 5_000 });
    await expect(main).toBeVisible({ timeout: 5_000 });

    // Windows 桌面端显示三键并可派发窗口控制命令。
    const minBtn = page.getByRole("button", { name: "最小化" });
    const maxBtn = page.getByRole("button", { name: "最大化" });
    const closeBtn = page.getByRole("button", { name: "关闭" });
    await expect(minBtn).toBeVisible();
    await expect(maxBtn).toBeVisible();
    await expect(closeBtn).toBeVisible();

    // 画布在最大化前后都贴齐窗口上、右边缘且无圆角，关闭键恒在窗口右上角热区；
    // 顶栏位于滚动区之外，滚动区（及其滚动条）从顶栏下沿开始。
    const sheet = page.locator("[data-canvas-sheet]");
    async function expectFlushChrome() {
      const metrics = await sheet.evaluate((el) => {
        const close = document.querySelector('button[aria-label="关闭"]');
        const header = el.querySelector("header");
        const scroll = el.querySelector("[data-canvas-scroll]");
        const rect = el.getBoundingClientRect();
        return {
          radius: window.getComputedStyle(el).borderTopRightRadius,
          sheetTop: rect.top,
          sheetRightGap: window.innerWidth - rect.right,
          closeTop: close?.getBoundingClientRect().top ?? -1,
          closeRightGap: close ? window.innerWidth - close.getBoundingClientRect().right : -1,
          headerBottom: header?.getBoundingClientRect().bottom ?? -1,
          scrollTop: scroll?.getBoundingClientRect().top ?? -1,
          headerInScroll: Boolean(header?.closest("[data-canvas-scroll]")),
        };
      });
      expect(metrics.radius).toBe("0px");
      expect(metrics.sheetTop).toBeLessThanOrEqual(0.5);
      expect(metrics.sheetRightGap).toBeLessThanOrEqual(0.5);
      expect(metrics.closeTop).toBeLessThanOrEqual(0.5);
      expect(metrics.closeRightGap).toBeLessThanOrEqual(0.5);
      expect(metrics.headerInScroll).toBe(false);
      expect(metrics.scrollTop).toBeGreaterThanOrEqual(metrics.headerBottom - 0.5);
    }

    await minBtn.click();
    await expectFlushChrome();

    await maxBtn.click();
    const restoreBtn = page.getByRole("button", { name: "还原" });
    await expect(restoreBtn).toBeVisible();
    await expectFlushChrome();

    await restoreBtn.click();
    await expect(page.getByRole("button", { name: "最大化" })).toBeVisible();
    await expectFlushChrome();

    // 左栏底部仅保留已实现的“设置”入口，未实现占位项不再渲染。
    for (const label of ["知识库", "插件", "用量与审计"]) {
      await expect(sidebar.getByRole("button", { name: new RegExp(label) })).toHaveCount(0);
    }
    await expect(sidebar.getByRole("button", { name: "设置", exact: true })).toBeVisible();

    // 未配置 API Key 时空状态引导前往设置。
    await expect(page.getByRole("heading", { level: 1, name: "尚未配置 API 密钥" })).toBeVisible();
    const goSettingsBtn = page.getByRole("button", { name: "前往设置" });
    await expect(goSettingsBtn).toBeVisible();

    // 校验可点击按钮与列表项具备手型指针，禁用态与非交互标题栏保持默认指针。
    await expect(goSettingsBtn).toHaveCSS("cursor", "pointer");
    await expect(sidebar.getByRole("button", { name: "新建会话" })).toHaveCSS("cursor", "pointer");
    await expect(sidebar.getByRole("button", { name: "设置", exact: true })).toHaveCSS(
      "cursor",
      "pointer",
    );
    await expect(minBtn).toHaveCSS("cursor", "pointer");
    await expect(page.getByRole("button", { name: "发送" })).not.toHaveCSS("cursor", "pointer");
    await expect(banner).not.toHaveCSS("cursor", "pointer");

    // 校验语义 Token 已真实挂载且通顶双栏几何正确。
    const shellMetrics = await page.locator("#root > div").evaluate((el) => {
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
    expect(shellMetrics.display).toBe("flex");
    expect(shellMetrics.flexDirection).toBe("row");
    expect(shellMetrics.backgroundColor).toBe("rgb(238, 241, 245)");
    expect(shellMetrics.color).toBe("rgb(24, 26, 31)");
    expect(Math.abs(shellMetrics.height - shellMetrics.viewportHeight)).toBeLessThanOrEqual(1);

    const sidebarBg = await sidebar.evaluate((el) => window.getComputedStyle(el).backgroundColor);
    expect(sidebarBg).toBe("rgb(238, 241, 245)");
    const canvasBg = await page
      .locator("[data-canvas-sheet]")
      .evaluate((el) => window.getComputedStyle(el).backgroundColor);
    expect(canvasBg).toBe("rgb(250, 251, 253)");

    const sidebarBox = await sidebar.boundingBox();
    const bannerBox = await banner.boundingBox();
    const mainBox = await main.boundingBox();
    expect(sidebarBox).not.toBeNull();
    expect(bannerBox).not.toBeNull();
    expect(mainBox).not.toBeNull();
    if (sidebarBox && bannerBox && mainBox) {
      expect(sidebarBox.y).toBeLessThanOrEqual(1);
      // 右栏画布贴齐窗口顶边，顶栏从窗口最上沿开始。
      expect(bannerBox.y).toBeLessThanOrEqual(1);
      expect(bannerBox.x).toBeGreaterThanOrEqual(sidebarBox.width - 1);
      expect(mainBox.y).toBeGreaterThanOrEqual(bannerBox.y + bannerBox.height - 1);
    }

    const invoked = await readInvokedCommands(page);
    expect(invoked).toContain("get_runtime_status");
    expect(invoked).toContain("plugin:window|minimize");
    expect(invoked).toContain("plugin:window|toggle_maximize");
    expect(errors.pageErrors).toEqual([]);
    expect(errors.consoleErrors).toEqual([]);
  });

  test("macOS 隐藏三键，左栏与收折后的右栏导航条均保留 72px 交通灯安全距与拖拽区", async ({ page }) => {
    const errors = trackPageErrors(page);
    await installTauriMock(page, {
      platform: "macos",
      apiKeyConfigured: true,
    });

    await page.goto("/");

    await expect(page.getByRole("heading", { level: 1, name: "开始新对话" })).toBeVisible();
    await expect(page.getByRole("button", { name: "最小化" })).toHaveCount(0);
    await expect(page.getByRole("button", { name: "最大化" })).toHaveCount(0);
    await expect(page.getByRole("button", { name: "关闭" })).toHaveCount(0);

    const sidebarDragPadding = await page
      .locator("nav [data-tauri-drag-region]")
      .evaluate((el) => Number.parseFloat(window.getComputedStyle(el).paddingLeft));
    expect(sidebarDragPadding).toBe(72);

    // 收折左栏后，右栏顶栏仍保留 72px 左侧安全距、拖拽区以及展开按钮。
    await page.getByRole("button", { name: "收起侧栏" }).click();
    await expect(page.getByRole("navigation", { name: "侧栏" })).toHaveCount(0);

    const banner = page.getByRole("banner");
    await expect(banner).toHaveAttribute("data-tauri-drag-region", "true");
    const collapsedBannerPadding = await banner.evaluate((el) =>
      Number.parseFloat(window.getComputedStyle(el).paddingLeft),
    );
    expect(collapsedBannerPadding).toBe(72);
    await expect(page.getByRole("button", { name: "展开侧栏" })).toBeVisible();

    await page.getByRole("button", { name: "展开侧栏" }).click();
    await expect(page.getByRole("navigation", { name: "侧栏" })).toBeVisible();

    expect(errors.pageErrors).toEqual([]);
    expect(errors.consoleErrors).toEqual([]);
  });

  test("设置页支持亮暗切换、钥匙串保存与清除、非法 URL 报错保留状态、关于版本诊断及零密钥 localStorage", async ({
    page,
  }) => {
    const errors = trackPageErrors(page);
    await installTauriMock(page, {
      platform: "windows",
      apiKeyConfigured: false,
      app_info: {
        ok: true,
        value: { coreName: "agent-core", coreVersion: "0.1.0", shellVersion: "0.2.0" },
      },
    });

    await page.goto("/");
    await page.getByRole("button", { name: "设置", exact: true }).click();

    // 独立设置全页：隐藏对话侧栏，展示设置导航与 4 个分类 Tab，默认落在“通用”。
    await expect(page.getByRole("navigation", { name: "侧栏" })).toHaveCount(0);
    await expect(page.getByRole("navigation", { name: "设置导航" })).toBeVisible();
    await expect(page.getByRole("heading", { level: 1, name: "通用" })).toBeVisible();

    // 切换深色外观，验证微型预览选择卡与 html[data-theme] 及画布底色实时换肤，同时核验设置页控件指针。
    const themeGroup = page.getByRole("radiogroup", { name: "主题外观" });
    const darkThemeRadio = themeGroup.getByRole("radio", { name: "深色" });
    await expect(darkThemeRadio).toHaveCSS("cursor", "pointer");
    await expect(page.getByRole("switch", { name: "不限" })).toHaveCSS("cursor", "pointer");
    await expect(page.getByRole("tab", { name: "关于" })).toHaveCSS("cursor", "pointer");
    await darkThemeRadio.click();
    await expect(page.locator("html")).toHaveAttribute("data-theme", "dark");
    const darkBg = await page
      .locator("[data-canvas-sheet]")
      .evaluate((el) => window.getComputedStyle(el).backgroundColor);
    expect(darkBg).toBe("rgb(22, 25, 32)");

    await themeGroup.getByRole("radio", { name: "浅色" }).click();
    await expect(page.locator("html")).toHaveAttribute("data-theme", "light");
    const lightBg = await page
      .locator("[data-canvas-sheet]")
      .evaluate((el) => window.getComputedStyle(el).backgroundColor);
    expect(lightBg).toBe("rgb(250, 251, 253)");

    // 切到“关于”Tab 检查品牌卡片、版本徽章与运行环境诊断。
    await page.getByRole("tab", { name: "关于" }).click();
    await expect(page.getByRole("heading", { level: 1, name: "关于" })).toBeVisible();
    await expect(page.getByText("v0.2.0")).toBeVisible();
    await expect(page.getByText("agent-core 0.1.0")).toBeVisible();
    await expect(page.getByText("0.2.0", { exact: true })).toBeVisible();
    await expect(page.getByRole("button", { name: "复制信息" })).toBeVisible();

    // 切到“模型广场”Tab，打开默认服务商弹窗并保存新 API Key：保存成功后弹窗自动关闭，重开密码框清空且占位切为“已配置，留空保持不变”，localStorage 零密钥。
    await page.getByRole("tab", { name: "模型广场" }).click();
    await expect(page.getByRole("heading", { level: 1, name: "模型广场" })).toBeVisible();
    await page.getByRole("button", { name: "编辑 Anthropic 默认" }).click();
    let editDialog = page.getByRole("dialog", { name: "编辑服务商：Anthropic 默认" });
    await expect(editDialog).toBeVisible();
    await editDialog.getByLabel("API 密钥").fill("sk-ant-e2e-secret-token");
    await editDialog.getByRole("button", { name: "保存配置" }).click();
    await expect(editDialog).toHaveCount(0);

    await page.getByRole("button", { name: "编辑 Anthropic 默认" }).click();
    editDialog = page.getByRole("dialog", { name: "编辑服务商：Anthropic 默认" });
    await expect(editDialog.getByLabel("API 密钥")).toHaveValue("");
    await expect(editDialog.getByLabel("API 密钥")).toHaveAttribute(
      "placeholder",
      "已配置，留空保持不变",
    );
    await expect(editDialog.getByRole("button", { name: "清除" })).toBeVisible();
    await expect(editDialog.getByText("钥匙串状态")).toHaveCount(0);

    const storageSnapshot = await page.evaluate(() => {
      const entries: Array<[string, string]> = [];
      for (let i = 0; i < window.localStorage.length; i += 1) {
        const k = window.localStorage.key(i);
        if (k !== null) entries.push([k, window.localStorage.getItem(k) ?? ""]);
      }
      return entries;
    });
    expect(storageSnapshot).toEqual([["zach-agent:theme", "light"]]);

    // 编辑默认预设时不显示 Base URL 控件，点击行内“清除”后弹窗保持打开、占位切回“输入 API 密钥”且按钮消失。
    await expect(editDialog.getByLabel("Base URL")).toHaveCount(0);
    await editDialog.getByRole("button", { name: "清除" }).click();
    await expect(editDialog.getByLabel("API 密钥")).toHaveAttribute("placeholder", "输入 API 密钥");
    await expect(editDialog.getByRole("button", { name: "清除" })).toHaveCount(0);
    await editDialog.getByRole("button", { name: "关闭对话框" }).click();
    await expect(editDialog).toHaveCount(0);

    // 在新建自定义服务商中提交非法 URL：先切换服务商为“自定义”，报错时弹窗保持打开并内联展示 role=alert。
    await page.getByRole("button", { name: "添加服务商" }).click();
    const customDialog = page.getByRole("dialog", { name: "添加服务商" });
    await expect(customDialog.getByRole("combobox", { name: "服务商" })).toHaveCSS(
      "cursor",
      "pointer",
    );
    await selectCustomOption(page, "服务商", "自定义");
    await customDialog.getByLabel("配置名称").fill("自定义非法地址测试");
    await customDialog.getByLabel("Base URL").fill("file:///etc/passwd");
    await customDialog.getByRole("button", { name: "保存配置" }).click();

    const alert = customDialog.getByRole("alert");
    await expect(alert).toBeVisible();
    await expect(alert).toContainText("仅允许 http:// 或 https:// 协议");
    await customDialog.getByRole("button", { name: "关闭对话框" }).click();
    await expect(customDialog).toHaveCount(0);

    expect(await readInvokedCommands(page)).toContain("app_info");
    expect(errors.pageErrors).toEqual([]);
    expect(errors.consoleErrors).toEqual([]);
  });

  test("app_info 返回错误时在设置关于区展示可识别错误提示且页面不崩溃", async ({ page }) => {
    const errors = trackPageErrors(page);
    await installTauriMock(page, {
      platform: "windows",
      apiKeyConfigured: true,
      app_info: { ok: false, error: "command app_info not allowed" },
    });

    await page.goto("/");
    await page.getByRole("button", { name: "设置", exact: true }).click();
    await page.getByRole("tab", { name: "关于" }).click();

    const alert = page.getByRole("alert");
    await expect(alert).toBeVisible();
    await expect(alert).toContainText("无法读取版本信息");
    await expect(alert).toContainText("command app_info not allowed");
    await expect(page.getByText("桌面壳")).toHaveCount(0);

    expect(errors.pageErrors).toEqual([]);
    expect(errors.consoleErrors).toEqual([]);
  });

  test("流式多轮对话、切设置返回保留转录、停止取消、流内报错与新建会话隔离旧 runId", async ({
    page,
  }) => {
    const errors = trackPageErrors(page);
    await installTauriMock(page, {
      platform: "windows",
      apiKeyConfigured: true,
      sendPlans: [
        // 第 1 轮：先发第一段并挂起，测试切设置返回期间仍保留对话并继续接收增量。
        {
          kind: "stream",
          sessionId: "sess-e2e-1",
          runId: "run-e2e-1",
          chunks: [{ delayMs: 10, delta: "第一段输出\n\n第二段" }],
          holdOpen: true,
        },
        // 第 2 轮：续接 sessionId，挂起等待点击停止取消。
        {
          kind: "stream",
          runId: "run-e2e-2",
          chunks: [{ delayMs: 10, delta: "准备停止的输出" }],
          holdOpen: true,
        },
        // 第 3 轮：流内 PROVIDER_ERROR。
        {
          kind: "stream",
          runId: "run-e2e-3",
          chunks: [],
          outcome: "failed",
          error: { code: "PROVIDER_ERROR", message: "上游服务限流 429", retryable: true },
        },
        // 第 4 轮：流式进行中点击“新建会话”，先 cancelRun 再隔离迟到事件。
        {
          kind: "stream",
          runId: "run-e2e-4",
          chunks: [{ delayMs: 10, delta: "旧会话半截输出" }],
          holdOpen: true,
        },
      ],
    });

    await page.goto("/");
    const composer = page.getByLabel("输入消息");
    await composer.fill("请总结今天的变更");
    await composer.press("Enter");

    const transcript = page.getByLabel("对话记录");
    await expect(transcript.getByText("请总结今天的变更")).toBeVisible();
    await expect(transcript.getByText("第一段输出")).toBeVisible();
    await expect(page.getByRole("button", { name: "停止生成" })).toBeVisible();

    // 切入独立设置视图，期间第 1 轮继续推送增量并完成，再切回对话检查完整保留。
    await page.getByRole("button", { name: "设置" }).click();
    await expect(page.getByRole("heading", { level: 1, name: "通用" })).toBeVisible();
    await expect(page.getByRole("navigation", { name: "侧栏" })).toHaveCount(0);

    await emitMockEvent(page, "run-e2e-1", {
      sessionId: "sess-e2e-1",
      runId: "run-e2e-1",
      seq: 99,
      type: "text_delta",
      stepIndex: 0,
      blockIndex: 0,
      delta: "完整收尾",
    });
    await finishMockRun(page, "run-e2e-1", "completed");

    await page.getByRole("button", { name: "返回对话" }).click();
    await expect(transcript.getByText("请总结今天的变更")).toBeVisible();
    await expect(transcript.getByText("第一段输出")).toBeVisible();
    await expect(transcript.getByText("第二段完整收尾")).toBeVisible();

    // 第 2 轮带 sessionId 发送，生成中点击停止按钮调用 cancel_run 收敛。
    await composer.fill("继续解释细节");
    await composer.press("Enter");
    await expect(transcript.getByText("准备停止的输出")).toBeVisible();
    await page.getByRole("button", { name: "停止生成" }).click();
    await expect(transcript.getByText("已停止生成")).toBeVisible();

    // 第 3 轮流内 PROVIDER_ERROR 内联展示 role=alert。
    await composer.fill("触发上游错误");
    await composer.press("Enter");
    const streamAlert = page.getByRole("alert");
    await expect(streamAlert).toBeVisible();
    await expect(streamAlert).toContainText("上游服务限流 429");

    // 第 4 轮进行中点击“新建会话”：不中断后台流，旧会话在左栏亮起呼吸点并严格隔离迟到增量。
    await composer.fill("准备切新会话");
    await composer.press("Enter");
    await expect(transcript.getByText("旧会话半截输出")).toBeVisible();

    await page.getByRole("button", { name: "新建会话" }).click();
    await expect(page.getByRole("heading", { level: 1, name: "开始新对话" })).toBeVisible();

    const sidebar = page.getByRole("navigation", { name: "侧栏" });
    const bgSessionRow = sidebar.locator("[data-session-id='sess-e2e-1']");
    await expect(bgSessionRow.getByLabel("正在生成")).toBeVisible();
    await expect(bgSessionRow.getByRole("button", { name: "删除会话：请总结今天的变更" })).toBeDisabled();

    await emitMockEvent(page, "run-e2e-4", {
      sessionId: "sess-e2e-1",
      runId: "run-e2e-4",
      seq: 120,
      type: "text_delta",
      stepIndex: 0,
      blockIndex: 0,
      delta: "后台继续生成的尾巴",
    });
    await expect(page.getByText("后台继续生成的尾巴")).toHaveCount(0);

    // 切回 sess-e2e-1 确认后台输出已完整累积，随后收尾并解除呼吸点。
    await bgSessionRow.getByRole("button", { name: /^请总结今天的变更/ }).click();
    await expect(transcript.getByText("旧会话半截输出后台继续生成的尾巴")).toBeVisible();
    await finishMockRun(page, "run-e2e-4", "completed");
    await expect(bgSessionRow.getByLabel("正在生成")).toHaveCount(0);

    // 校验第 2 轮携带了第 1 轮的 sessionId，且显式停止调用了 cancel_run（新建会话未强杀后台流）。
    const calls = await readInvokedCalls(page);
    const sendCalls = calls.filter((c) => c.cmd === "send_message");
    expect(sendCalls).toHaveLength(4);
    expect((sendCalls[1]?.args as { input?: { sessionId?: string } })?.input?.sessionId).toBe(
      "sess-e2e-1",
    );
    const cancelCalls = calls.filter((c) => c.cmd === "cancel_run");
    expect(cancelCalls).toHaveLength(1);

    expect(errors.pageErrors).toEqual([]);
    expect(errors.consoleErrors).toEqual([]);
  });

  test("左栏时间分组冷启动加载、会话切换、行内重命名校验与安全删除闭环", async ({ page }) => {
    const errors = trackPageErrors(page);
    const now = Date.now();
    const yesterday = now - 24 * 60 * 60 * 1000;
    const earlier = now - 5 * 24 * 60 * 60 * 1000;

    await installTauriMock(page, {
      platform: "windows",
      apiKeyConfigured: true,
      initialSessions: [
        {
          id: "sess-today",
          title: "SQLite 持久化改造",
          model: "claude-sonnet-4-5",
          createdAtMs: now - 3_000,
          updatedAtMs: now,
          isActive: false,
        },
        {
          id: "sess-yesterday",
          title: "IPC 流事件契约评审",
          model: "claude-sonnet-4-5",
          createdAtMs: yesterday - 2_000,
          updatedAtMs: yesterday,
          isActive: false,
        },
        {
          id: "sess-earlier",
          title: "早期视觉标尺校准",
          createdAtMs: earlier,
          updatedAtMs: earlier,
          isActive: false,
        },
      ],
      initialMessages: {
        "sess-today": [
          { id: "m-t1", role: "user", content: "确认单文件落盘路径" },
          { id: "m-t2", role: "assistant", content: "位于 app_data_dir/zach-agent.sqlite。", status: "completed" },
        ],
        "sess-yesterday": [
          { id: "m-y1", role: "user", content: "列出新增命令" },
          { id: "m-y2", role: "assistant", content: "共新增 4 个最小授权会话管理命令。", status: "completed" },
        ],
        "sess-earlier": [
          { id: "m-e1", role: "user", content: "左栏对比度红线" },
          { id: "m-e2", role: "assistant", content: "左栏内联报错仅使用 text-danger。", status: "completed" },
        ],
      },
    });

    await page.goto("/");

    const sidebar = page.getByRole("navigation", { name: "侧栏" });
    await expect(sidebar.getByRole("region", { name: "今天" })).toBeVisible();
    await expect(sidebar.getByRole("region", { name: "昨天" })).toBeVisible();
    await expect(sidebar.getByRole("region", { name: "更早" })).toBeVisible();

    // 冷启动自动加载 sessions[0]。
    await expect(page.getByText("位于 app_data_dir/zach-agent.sqlite。")).toBeVisible();
    await expect(page.getByRole("banner")).toContainText("SQLite 持久化改造");

    // 切换至昨天会话。
    await sidebar.getByRole("button", { name: "IPC 流事件契约评审", exact: true }).click();
    await expect(page.getByText("共新增 4 个最小授权会话管理命令。")).toBeVisible();
    await expect(page.getByRole("banner")).toContainText("IPC 流事件契约评审");

    // 悬停展示重命名按钮，提交空白标题验证左栏 text-danger 报错且无 bg-danger-soft。
    const yesterdayRow = sidebar.locator("[data-session-id='sess-yesterday']");
    await yesterdayRow.hover();
    await yesterdayRow.getByRole("button", { name: "重命名会话：IPC 流事件契约评审" }).click();
    const renameInput = sidebar.getByLabel("编辑会话标题");
    await renameInput.fill("   ");
    await renameInput.press("Enter");

    const sidebarAlert = sidebar.getByRole("alert");
    await expect(sidebarAlert).toBeVisible();
    await expect(sidebarAlert).toContainText("会话标题不能为空");
    const alertBg = await sidebarAlert.evaluate((el) => window.getComputedStyle(el).backgroundColor);
    expect(alertBg).toBe("rgba(0, 0, 0, 0)");

    await renameInput.fill("ADR-0011 契约定稿");
    await renameInput.press("Enter");
    await expect(page.getByRole("banner")).toContainText("ADR-0011 契约定稿");
    await expect(sidebar.getByRole("alert")).toHaveCount(0);

    // 悬停更早会话执行行内轻确认删除：先取消，再确认删除。
    const earlierRow = sidebar.locator("[data-session-id='sess-earlier']");
    await earlierRow.hover();
    await earlierRow.getByRole("button", { name: "删除会话：早期视觉标尺校准" }).click();
    await expect(sidebar.getByText("删除此会话？")).toBeVisible();
    await sidebar.getByRole("button", { name: "取消删除" }).click();
    await expect(sidebar.getByRole("button", { name: "早期视觉标尺校准", exact: true })).toBeVisible();

    await earlierRow.hover();
    await earlierRow.getByRole("button", { name: "删除会话：早期视觉标尺校准" }).click();
    await sidebar.getByRole("button", { name: "确认删除" }).click();
    await expect(sidebar.getByRole("button", { name: "早期视觉标尺校准", exact: true })).toHaveCount(0);
    await expect(sidebar.getByRole("region", { name: "更早" })).toHaveCount(0);

    const invoked = await readInvokedCommands(page);
    expect(invoked).toContain("list_sessions");
    expect(invoked).toContain("get_session_detail");
    expect(invoked).toContain("rename_session");
    expect(invoked).toContain("delete_session");

    // 切换至深色外观核验左栏暗色 Token 与报错色（无浅红底）。
    await sidebar.getByRole("button", { name: "设置", exact: true }).click();
    await page
      .getByRole("radiogroup", { name: "主题外观" })
      .getByRole("radio", { name: "深色" })
      .click();
    await expect(page.locator("html")).toHaveAttribute("data-theme", "dark");

    await page.getByRole("button", { name: "返回对话" }).click();
    const darkSidebarBg = await sidebar.evaluate((el) => window.getComputedStyle(el).backgroundColor);
    expect(darkSidebarBg).toBe("rgb(16, 18, 22)");
    await yesterdayRow.hover();
    await yesterdayRow.getByRole("button", { name: "重命名会话：ADR-0011 契约定稿" }).click();
    const darkRenameInput = sidebar.getByLabel("编辑会话标题");
    await darkRenameInput.fill("   ");
    await darkRenameInput.press("Enter");
    const darkAlert = sidebar.getByRole("alert");
    await expect(darkAlert).toBeVisible();
    const darkAlertStyle = await darkAlert.evaluate((el) => {
      const style = window.getComputedStyle(el);
      return { color: style.color, bg: style.backgroundColor };
    });
    expect(darkAlertStyle).toEqual({ color: "rgb(255, 105, 97)", bg: "rgba(0, 0, 0, 0)" });
    await darkRenameInput.press("Escape");

    expect(errors.pageErrors).toEqual([]);
    expect(errors.consoleErrors).toEqual([]);
  });

  test("缺少 Tauri 运行时时隐藏三键、展示清晰降级提示且无未捕获异常", async ({ page }) => {
    const errors = trackPageErrors(page);

    await page.goto("/");

    await expect(page.getByRole("navigation", { name: "侧栏" })).toBeVisible({ timeout: 5_000 });
    await expect(page.getByRole("banner")).toBeVisible({ timeout: 5_000 });
    await expect(page.getByRole("button", { name: "最小化" })).toHaveCount(0);
    await expect(page.getByRole("button", { name: "最大化" })).toHaveCount(0);
    await expect(page.getByRole("button", { name: "关闭" })).toHaveCount(0);

    await expect(page.getByRole("heading", { level: 1, name: "当前为浏览器预览模式" })).toBeVisible();
    await expect(page.getByRole("status")).toContainText("对话与本地工具仅在桌面应用中可用");
    await expect(page.getByRole("button", { name: "发送" })).toBeDisabled();

    // 切入独立设置页各 Tab 验证无运行时降级与关于区平静提示（无红框报错且无未捕获异常）。
    await page.getByRole("button", { name: "设置", exact: true }).click();
    await expect(page.getByRole("heading", { level: 1, name: "通用" })).toBeVisible();
    await expect(page.getByRole("alert")).toHaveCount(0);

    await page.getByRole("tab", { name: "模型广场" }).click();
    await expect(page.getByRole("button", { name: "添加服务商" })).toBeDisabled();
    await expect(page.getByRole("alert")).toHaveCount(0);

    await page.getByRole("tab", { name: "安全与权限" }).click();
    await expect(page.getByRole("button", { name: "保存安全策略" })).toHaveCount(0);
    await expect(page.getByRole("button", { name: "添加规则" })).toBeDisabled();
    const disabledSegmentedRadio = page
      .getByRole("radiogroup", { name: "读取文件" })
      .getByRole("radio", { name: "允许" });
    await expect(disabledSegmentedRadio).toBeDisabled();
    await expect(disabledSegmentedRadio).not.toHaveCSS("cursor", "pointer");
    await expect(page.getByRole("button", { name: "添加规则" })).not.toHaveCSS("cursor", "pointer");
    await expect(page.getByRole("alert")).toHaveCount(0);

    await page.getByRole("tab", { name: "关于" }).click();
    await expect(page.getByText("浏览器预览模式未连接桌面端运行时")).toBeVisible();
    await expect(page.getByRole("alert")).toHaveCount(0);

    expect(errors.pageErrors).toEqual([]);
    expect(errors.consoleErrors).toEqual([]);
  });
});
