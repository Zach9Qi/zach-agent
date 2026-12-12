import { expect, test } from "@playwright/test";

import {
  expectNoRuntimeErrors,
  getSidebar,
  getTranscript,
  openSettingsTab,
  sendChatMessage,
  settleTransitions,
  switchTheme,
  trackPageErrors,
} from "./helpers";
import { assertNoWorkbenchHorizontalOverflow } from "./layout-invariants";
import { DUAL_SCHEMES, saveAcceptanceScreenshot } from "./screenshot";
import {
  emitMockEvent,
  emitMockTerminalRegistryEvent,
  finishMockRun,
  installTauriMock,
  readInvokedCalls,
  readInvokedCommands,
} from "./tauri-mock";

test.describe("桌面双栏工作台端到端冒烟路径", () => {
  test.use({ colorScheme: "light" });

  test("Windows 桌面端渲染通顶双栏、未实现占位已隐藏、窗口三键与语义 Token 样式", async ({ page }) => {
    const errors = trackPageErrors(page);
    await installTauriMock(page, {
      platform: "windows",
      apiKeyConfigured: false,
    });

    await page.goto("/");

    const sidebar = getSidebar(page);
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

    // 统一 40px 底座顶栏贴齐窗口上沿且关闭键恒贴右上角 0px 热区；
    // 对话嵌面（rounded-sm）位于顶栏下方，滚动条只覆盖对话正文。
    const sheet = page.locator("[data-canvas-sheet]");
    async function expectFlushChrome() {
      const metrics = await sheet.evaluate((el) => {
        const close = document.querySelector('button[aria-label="关闭"]');
        const header = document.querySelector("header[data-tauri-drag-region]");
        const scroll = el.querySelector("[data-canvas-scroll]");
        const rect = el.getBoundingClientRect();
        const headerRect = header?.getBoundingClientRect();
        return {
          radius: window.getComputedStyle(el).borderTopRightRadius,
          headerTop: headerRect?.top ?? -1,
          headerRightGap: headerRect ? window.innerWidth - headerRect.right : -1,
          headerBottom: headerRect?.bottom ?? -1,
          sheetTop: rect.top,
          closeTop: close?.getBoundingClientRect().top ?? -1,
          closeRightGap: close ? window.innerWidth - close.getBoundingClientRect().right : -1,
          scrollTop: scroll?.getBoundingClientRect().top ?? -1,
          headerInScroll: Boolean(header?.closest("[data-canvas-scroll]")),
        };
      });
      expect(metrics.radius).toBe("8px");
      expect(metrics.headerTop).toBeLessThanOrEqual(0.5);
      expect(metrics.headerRightGap).toBeLessThanOrEqual(0.5);
      expect(metrics.sheetTop).toBeGreaterThanOrEqual(metrics.headerBottom - 0.5);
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

    // 生产态已注册内置终端右栏模块：顶栏展示右栏开关，但冷启动默认收起且整窗零横向溢出。
    await expect(page.getByRole("button", { name: "展开右侧面板" })).toBeVisible();
    await expect(page.locator("[data-right-pane]")).toHaveCount(0);
    await assertNoWorkbenchHorizontalOverflow(page, { expectWindowsCloseFlush: true });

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
    const canvasBg = await sheet.evaluate((el) => window.getComputedStyle(el).backgroundColor);
    expect(canvasBg).toBe("rgb(250, 251, 253)");

    const sidebarBox = await sidebar.boundingBox();
    const bannerBox = await banner.boundingBox();
    const mainBox = await main.boundingBox();
    expect(sidebarBox).not.toBeNull();
    expect(bannerBox).not.toBeNull();
    expect(mainBox).not.toBeNull();
    if (sidebarBox && bannerBox && mainBox) {
      // 统一 40px 底座顶栏居顶，左栏与中栏嵌面在其下方同高起跳。
      expect(bannerBox.y).toBeLessThanOrEqual(1);
      expect(sidebarBox.y).toBeGreaterThanOrEqual(bannerBox.y + bannerBox.height - 1);
      expect(mainBox.y).toBeGreaterThanOrEqual(bannerBox.y + bannerBox.height - 1);
      expect(mainBox.x).toBeGreaterThanOrEqual(sidebarBox.width - 1);
    }

    const invoked = await readInvokedCommands(page);
    expect(invoked).toContain("get_runtime_status");
    expect(invoked).toContain("terminal_watch_status");
    expect(invoked).not.toContain("terminal_create");
    expect(invoked).toContain("plugin:window|minimize");
    expect(invoked).toContain("plugin:window|toggle_maximize");
    expectNoRuntimeErrors(errors);
  });

  test("macOS 隐藏三键，统一顶栏在侧栏展开与收折态均保留 72px 交通灯安全距与拖拽区", async ({ page }) => {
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

    const banner = page.getByRole("banner");
    const leadingGroup = banner.locator("[data-tauri-drag-region]").first();
    const expandedPadding = await leadingGroup.evaluate((el) =>
      Number.parseFloat(window.getComputedStyle(el).paddingLeft),
    );
    expect(expandedPadding).toBe(72);

    // 收折左栏后，统一顶栏左侧仍保留 72px 安全距、拖拽区以及展开按钮。
    await page.getByRole("button", { name: "收起侧栏" }).click();
    await expect(getSidebar(page)).toHaveCount(0);

    await expect(banner).toHaveAttribute("data-tauri-drag-region", "true");
    const collapsedPadding = await leadingGroup.evaluate((el) =>
      Number.parseFloat(window.getComputedStyle(el).paddingLeft),
    );
    expect(collapsedPadding).toBe(72);
    await expect(page.getByRole("button", { name: "展开侧栏" })).toBeVisible();

    await page.getByRole("button", { name: "展开侧栏" }).click();
    await expect(getSidebar(page)).toBeVisible();

    expectNoRuntimeErrors(errors);
  });

  test("设置页支持亮暗实时换肤、关于版本诊断及零密钥 localStorage", async ({ page }) => {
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
    await openSettingsTab(page, "通用");

    // 独立设置全页：隐藏对话侧栏，展示设置导航与 4 个分类 Tab，默认落在“通用”。
    await expect(getSidebar(page)).toHaveCount(0);
    await expect(page.getByRole("navigation", { name: "设置导航" })).toBeVisible();
    await expect(page.getByRole("heading", { level: 1, name: "通用" })).toBeVisible();

    // 切换深色外观，验证微型预览选择卡与 html[data-theme] 及画布底色实时换肤，同时核验设置页控件指针。
    const themeGroup = page.getByRole("radiogroup", { name: "主题外观" });
    const darkThemeRadio = themeGroup.getByRole("radio", { name: "深色" });
    await expect(darkThemeRadio).toHaveCSS("cursor", "pointer");
    await expect(page.getByRole("switch", { name: "不限" })).toHaveCSS("cursor", "pointer");
    await expect(page.getByRole("tab", { name: "关于" })).toHaveCSS("cursor", "pointer");
    await switchTheme(page, "深色");
    await expect(page.locator("html")).toHaveAttribute("data-theme", "dark");
    const darkBg = await page
      .locator("[data-canvas-sheet]:visible")
      .evaluate((el) => window.getComputedStyle(el).backgroundColor);
    expect(darkBg).toBe("rgb(22, 25, 32)");

    await switchTheme(page, "浅色");
    await expect(page.locator("html")).toHaveAttribute("data-theme", "light");
    const lightBg = await page
      .locator("[data-canvas-sheet]:visible")
      .evaluate((el) => window.getComputedStyle(el).backgroundColor);
    expect(lightBg).toBe("rgb(250, 251, 253)");

    // 切到“关于”Tab 检查品牌卡片、版本徽章与运行环境诊断。
    await page.getByRole("tab", { name: "关于" }).click();
    await expect(page.getByRole("heading", { level: 1, name: "关于" })).toBeVisible();
    await expect(page.getByText("v0.2.0")).toBeVisible();
    await expect(page.getByText("agent-core 0.1.0")).toBeVisible();
    await expect(page.getByText("0.2.0", { exact: true })).toBeVisible();
    await expect(page.getByRole("button", { name: "复制信息" })).toBeVisible();

    const storageSnapshot = await page.evaluate(() => {
      const entries: Array<[string, string]> = [];
      for (let i = 0; i < window.localStorage.length; i += 1) {
        const k = window.localStorage.key(i);
        if (k !== null) entries.push([k, window.localStorage.getItem(k) ?? ""]);
      }
      return entries;
    });
    expect(storageSnapshot).toEqual([["zach-agent:theme", "light"]]);

    expect(await readInvokedCommands(page)).toContain("app_info");
    expectNoRuntimeErrors(errors);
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
        // 第 4 轮：流式进行中点击“新建会话”，不强杀后台流并隔离迟到事件。
        {
          kind: "stream",
          runId: "run-e2e-4",
          chunks: [{ delayMs: 10, delta: "旧会话半截输出" }],
          holdOpen: true,
        },
      ],
    });

    await page.goto("/");
    await sendChatMessage(page, "请总结今天的变更");

    const transcript = getTranscript(page);
    await expect(transcript.getByText("请总结今天的变更")).toBeVisible();
    await expect(transcript.getByText("第一段输出")).toBeVisible();
    await expect(page.getByRole("button", { name: "停止生成" })).toBeVisible();

    // 切入独立设置视图，期间第 1 轮继续推送增量并完成，再切回对话检查完整保留。
    await openSettingsTab(page, "通用");
    await expect(page.getByRole("heading", { level: 1, name: "通用" })).toBeVisible();
    await expect(getSidebar(page)).toHaveCount(0);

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
    await sendChatMessage(page, "继续解释细节");
    await expect(transcript.getByText("准备停止的输出")).toBeVisible();
    await page.getByRole("button", { name: "停止生成" }).click();
    await expect(transcript.getByText("已停止生成")).toBeVisible();

    // 第 3 轮流内 PROVIDER_ERROR 内联展示 role=alert。
    await sendChatMessage(page, "触发上游错误");
    const streamAlert = page.getByRole("alert");
    await expect(streamAlert).toBeVisible();
    await expect(streamAlert).toContainText("上游服务限流 429");

    // 第 4 轮进行中点击“新建会话”：不中断后台流，旧会话在左栏亮起呼吸点并严格隔离迟到增量。
    await sendChatMessage(page, "准备切新会话");
    await expect(transcript.getByText("旧会话半截输出")).toBeVisible();

    await page.getByRole("button", { name: "新建会话" }).click();
    await expect(page.getByRole("heading", { level: 1, name: "开始新对话" })).toBeVisible();

    const sidebar = getSidebar(page);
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

    expectNoRuntimeErrors(errors);
  });

  test("左栏时间分组冷启动加载、会话切换、悬停操作与亮暗报错色对比度", async ({ page }) => {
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
          approvalMode: "auto_edit",
          createdAtMs: now - 3_000,
          updatedAtMs: now,
          isActive: false,
        },
        {
          id: "sess-yesterday",
          title: "IPC 流事件契约评审",
          model: "claude-sonnet-4-5",
          approvalMode: "auto_edit",
          createdAtMs: yesterday - 2_000,
          updatedAtMs: yesterday,
          isActive: false,
        },
        {
          id: "sess-earlier",
          title: "早期视觉标尺校准",
          approvalMode: "auto_edit",
          createdAtMs: earlier,
          updatedAtMs: earlier,
          isActive: false,
        },
      ],
      initialMessages: {
        "sess-today": [
          { id: "m-t1", role: "user", content: "确认单文件落盘路径", createdAtMs: now - 1000 },
          {
            id: "m-t2",
            role: "assistant",
            content: "位于 app_data_dir/zach-agent.sqlite。",
            createdAtMs: now,
            status: "completed",
          },
        ],
        "sess-yesterday": [
          { id: "m-y1", role: "user", content: "列出新增命令", createdAtMs: yesterday - 1000 },
          {
            id: "m-y2",
            role: "assistant",
            content: "共新增 4 个最小授权会话管理命令。",
            createdAtMs: yesterday,
            status: "completed",
          },
        ],
        "sess-earlier": [
          { id: "m-e1", role: "user", content: "左栏对比度红线", createdAtMs: earlier - 1000 },
          {
            id: "m-e2",
            role: "assistant",
            content: "左栏内联报错仅使用纯文字危险色。",
            createdAtMs: earlier,
            status: "completed",
          },
        ],
      },
    });

    await page.goto("/");

    const sidebar = getSidebar(page);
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

    // 悬停展示重命名按钮，提交空白标题验证左栏透明底色报错。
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
    await openSettingsTab(page, "通用");
    await switchTheme(page, "深色");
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

    expectNoRuntimeErrors(errors);
  });

  test("缺少 Tauri 运行时时隐藏三键、展示清晰降级提示且无未捕获异常", async ({ page }) => {
    const errors = trackPageErrors(page);

    await page.goto("/");

    await expect(getSidebar(page)).toBeVisible({ timeout: 5_000 });
    await expect(page.getByRole("banner")).toBeVisible({ timeout: 5_000 });
    await expect(page.getByRole("button", { name: "最小化" })).toHaveCount(0);
    await expect(page.getByRole("button", { name: "最大化" })).toHaveCount(0);
    await expect(page.getByRole("button", { name: "关闭" })).toHaveCount(0);

    await expect(page.getByRole("heading", { level: 1, name: "当前为浏览器预览模式" })).toBeVisible();
    await expect(page.getByRole("status")).toContainText("对话与本地工具仅在桌面应用中可用");
    await expect(page.getByRole("button", { name: "发送" })).toBeDisabled();

    // 浏览器预览态展开工作面板展示克制空态并禁用终端写操作。
    await page.getByRole("button", { name: "展开右侧面板" }).click();
    const previewPane = page.getByRole("complementary", { name: "右侧工作面板" });
    await expect(previewPane).toBeVisible();
    await expect(previewPane.getByText("内置终端仅在桌面应用中可用")).toBeVisible();
    await expect(previewPane.getByRole("button", { name: "新建终端" })).toBeDisabled();
    await expect(previewPane.getByRole("button", { name: "清空终端屏幕" })).toBeDisabled();
    await page.getByRole("button", { name: "收起右侧面板" }).click();

    // 切入独立设置页各 Tab 验证无运行时降级与禁用控件默认指针（无红框报错且无未捕获异常）。
    await openSettingsTab(page, "通用");
    await expect(page.getByRole("heading", { level: 1, name: "通用" })).toBeVisible();
    await expect(page.getByRole("alert")).toHaveCount(0);

    await page.getByRole("tab", { name: "模型广场" }).click();
    await expect(page.getByRole("button", { name: "添加服务商" })).toBeDisabled();
    await expect(page.getByRole("alert")).toHaveCount(0);

    await page.getByRole("tab", { name: "安全与权限" }).click();
    await expect(page.getByRole("group", { name: "默认权限模式" })).toBeVisible();
    await expect(page.getByRole("group", { name: "敏感文件保护" })).toBeVisible();
    await expect(page.getByRole("group", { name: "工作区持久信任" })).toBeVisible();
    await expect(page.getByText("暂无工作区持久信任")).toBeVisible();
    await expect(page.getByRole("button", { name: "保存安全策略" })).toHaveCount(0);
    await expect(page.getByRole("button", { name: "恢复默认" })).toBeDisabled();
    await expect(page.getByRole("button", { name: "添加", exact: true })).toBeDisabled();
    const disabledSegmentedRadio = page
      .getByRole("radiogroup", { name: "新会话默认权限模式" })
      .getByRole("radio", { name: "仅查看" });
    await expect(disabledSegmentedRadio).toBeDisabled();
    await expect(disabledSegmentedRadio).not.toHaveCSS("cursor", "pointer");
    await expect(page.getByRole("button", { name: "恢复默认" })).not.toHaveCSS("cursor", "pointer");
    await expect(page.getByRole("button", { name: "添加", exact: true })).not.toHaveCSS(
      "cursor",
      "pointer",
    );
    await expect(page.getByRole("alert")).toHaveCount(0);

    await page.getByRole("tab", { name: "关于" }).click();
    await expect(page.getByText("浏览器预览模式未连接桌面端运行时")).toBeVisible();
    await expect(page.getByRole("alert")).toHaveCount(0);

    expectNoRuntimeErrors(errors);
  });

  test("T-087 等高嵌面三栏在 1440×860、1320px 临界态、1280px 互斥/底停靠与 880×560 窄屏下零溢出且三键贴角", async ({
    page,
  }, testInfo) => {
    const errors = trackPageErrors(page);
    await page.setViewportSize({ width: 1440, height: 860 });
    await installTauriMock(page, {
      platform: "windows",
      apiKeyConfigured: true,
    });

    await page.goto("/?rightPanePreview=1");
    await expect(page.getByRole("heading", { level: 1, name: "开始新对话" })).toBeVisible();

    // 冷启动默认收起工作面板，保持双栏零回归。
    const toggleBtn = page.getByRole("button", { name: "展开右侧面板" });
    await expect(toggleBtn).toBeVisible();
    await expect(page.getByRole("complementary", { name: "右侧工作面板" })).toHaveCount(0);
    await assertNoWorkbenchHorizontalOverflow(page, { expectWindowsCloseFlush: true });

    // Ctrl+J 展开右栏：单模块隐藏切换段、不重复渲染收起钮、三栏并存且右栏默认 480px，上报非零视口 DOMRect。
    await page.keyboard.press("Control+j");
    const pane = page.getByRole("complementary", { name: "右侧工作面板" });
    await expect(pane).toBeVisible();
    await expect(pane.getByText("内置终端开发态预览")).toBeVisible();
    await expect(getSidebar(page)).toBeVisible();
    await expect(pane.getByRole("tablist")).toHaveCount(0);
    await expect(pane.getByRole("button", { name: "收起右侧面板" })).toHaveCount(0);
    const initialPaneBox = await pane.boundingBox();
    expect(initialPaneBox).not.toBeNull();
    expect(Math.abs((initialPaneBox?.width ?? 0) - 480)).toBeLessThanOrEqual(1);
    const viewportEl = page.locator("[data-right-pane-viewport]");
    await expect(viewportEl).toHaveAttribute("data-viewport-width", /^[1-9]\d*$/);
    await expect(viewportEl).toHaveAttribute("data-viewport-height", /^[1-9]\d*$/);
    await assertNoWorkbenchHorizontalOverflow(page, { expectWindowsCloseFlush: true });
    await settleTransitions(page);
    await saveAcceptanceScreenshot(page, testInfo, "t087-three-column-1440-light.png");

    // 拖拽分隔手柄向左加宽 80px -> 约 560px，刷新重载后恢复持久化宽度。
    const resizer = page.getByRole("separator", { name: "调整右侧面板宽度" });
    const resizerBox = await resizer.boundingBox();
    expect(resizerBox).not.toBeNull();
    if (resizerBox) {
      const startX = resizerBox.x + resizerBox.width / 2;
      const startY = resizerBox.y + resizerBox.height / 2;
      await page.mouse.move(startX, startY);
      await page.mouse.down();
      await page.mouse.move(startX - 80, startY, { steps: 6 });
      await page.mouse.up();
    }
    const draggedBox = await pane.boundingBox();
    expect(Math.abs((draggedBox?.width ?? 0) - 560)).toBeLessThanOrEqual(2);
    expect(await page.evaluate(() => window.localStorage.getItem("zach-agent:right-pane-width"))).toBe(
      "560",
    );
    await assertNoWorkbenchHorizontalOverflow(page, { expectWindowsCloseFlush: true });

    await page.reload();
    await page.getByRole("button", { name: "展开右侧面板" }).click();
    const reloadedBox = await pane.boundingBox();
    expect(Math.abs((reloadedBox?.width ?? 0) - 560)).toBeLessThanOrEqual(2);

    // 双击分隔手柄复位至 480px。
    await page.getByRole("separator", { name: "调整右侧面板宽度" }).dblclick();
    const resetBox = await pane.boundingBox();
    expect(Math.abs((resetBox?.width ?? 0) - 480)).toBeLessThanOrEqual(1);

    // 1320px 精确临界态：三栏并存，右栏 480px，中栏保留 606px，零横向溢出。
    await page.setViewportSize({ width: 1320, height: 800 });
    await expect(getSidebar(page)).toBeVisible();
    await expect(pane).toBeVisible();
    const boundaryBox = await pane.boundingBox();
    expect(Math.abs((boundaryBox?.width ?? 0) - 480)).toBeLessThanOrEqual(1);
    const chatBoxAt1320 = await page.locator("[data-canvas-scroll]").boundingBox();
    expect(chatBoxAt1320?.width ?? 0).toBeGreaterThanOrEqual(600);
    await assertNoWorkbenchHorizontalOverflow(page, { expectWindowsCloseFlush: true });

    // 规则 ②：拖窄跨过 1320px（1280px）时自动收折左栏，避免中右挤压。
    await page.setViewportSize({ width: 1280, height: 800 });
    await expect(getSidebar(page)).toHaveCount(0);
    await expect(pane).toBeVisible();
    await assertNoWorkbenchHorizontalOverflow(page, { expectWindowsCloseFlush: true });

    // 一键切至底部停靠：面板位于中栏下方（默认 260px 高），且自动恢复被动收折的 220px 左栏和平共存。
    await pane.getByRole("button", { name: "停靠到底部" }).click();
    const bottomPane = page.getByRole("complementary", { name: "底部工作面板" });
    await expect(bottomPane).toBeVisible();
    const bottomBox = await bottomPane.boundingBox();
    expect(Math.abs((bottomBox?.height ?? 0) - 260)).toBeLessThanOrEqual(1);
    await expect(getSidebar(page)).toBeVisible();
    await expect(bottomPane).toBeVisible();
    await assertNoWorkbenchHorizontalOverflow(page, { expectWindowsCloseFlush: true });
    await settleTransitions(page);
    await saveAcceptanceScreenshot(page, testInfo, "t087-bottom-dock-1280-light.png");

    // 底部停靠纵向拖拽调高 60px -> 320px，刷新重载后恢复底部方位与 320px 高度，双击复位回 260px。
    const hResizer = page.getByRole("separator", { name: "调整底部面板高度" });
    const hResizerBox = await hResizer.boundingBox();
    expect(hResizerBox).not.toBeNull();
    if (hResizerBox) {
      const startX = hResizerBox.x + hResizerBox.width / 2;
      const startY = hResizerBox.y + hResizerBox.height / 2;
      await page.mouse.move(startX, startY);
      await page.mouse.down();
      await page.mouse.move(startX, startY - 60, { steps: 6 });
      await page.mouse.up();
    }
    const draggedBottomBox = await bottomPane.boundingBox();
    expect(Math.abs((draggedBottomBox?.height ?? 0) - 320)).toBeLessThanOrEqual(2);
    expect(await page.evaluate(() => window.localStorage.getItem("zach-agent:right-pane-dock"))).toBe(
      "bottom",
    );
    expect(await page.evaluate(() => window.localStorage.getItem("zach-agent:right-pane-height"))).toBe(
      "320",
    );

    await page.reload();
    await page.getByRole("button", { name: "展开底部面板" }).click();
    const reloadedBottomBox = await bottomPane.boundingBox();
    expect(Math.abs((reloadedBottomBox?.height ?? 0) - 320)).toBeLessThanOrEqual(2);
    await page.getByRole("separator", { name: "调整底部面板高度" }).dblclick();
    const resetBottomBox = await bottomPane.boundingBox();
    expect(Math.abs((resetBottomBox?.height ?? 0) - 260)).toBeLessThanOrEqual(1);

    // 880×560 最小窗口下底部停靠与 220px 左栏和平并存，对话区保持 >= 240px 高度且整窗零溢出。
    await page.setViewportSize({ width: 880, height: 560 });
    await expect(getSidebar(page)).toBeVisible();
    await expect(bottomPane).toBeVisible();
    const chatBoxBottom880 = await page.locator("[data-canvas-scroll]").boundingBox();
    const bottomPane880 = await bottomPane.boundingBox();
    expect(chatBoxBottom880?.height ?? 0).toBeGreaterThanOrEqual(239.5);
    expect(Math.abs((bottomPane880?.height ?? 0) - 260)).toBeLessThanOrEqual(1);
    await assertNoWorkbenchHorizontalOverflow(page, { expectWindowsCloseFlush: true });
    await settleTransitions(page);
    await saveAcceptanceScreenshot(page, testInfo, "t087-bottom-dock-880-light.png");

    // 切回右侧停靠：在 880×560 (< 1320px) 下自动收折左栏，右栏钳位至 440px、中栏 >= 420px、整窗零溢出且关闭键贴角。
    await bottomPane.getByRole("button", { name: "停靠到右侧" }).click();
    await expect(pane).toBeVisible();
    await expect(getSidebar(page)).toHaveCount(0);
    const minPaneBox = await pane.boundingBox();
    expect(Math.abs((minPaneBox?.width ?? 0) - 440)).toBeLessThanOrEqual(1);
    await assertNoWorkbenchHorizontalOverflow(page, { expectWindowsCloseFlush: true });
    await settleTransitions(page);
    await saveAcceptanceScreenshot(page, testInfo, "t087-narrow-880-light.png");

    // 420px 窄中栏下打开 ModelSwitcher 与 WorkspacePicker：弹层收缩在 [data-canvas-scroll] 内，零溢出且右上角操作键完整可见。
    const scrollerBoxAt880 = await page.locator("[data-canvas-scroll]").boundingBox();
    expect(scrollerBoxAt880).not.toBeNull();
    await page.getByRole("button", { name: /模型配置/ }).click();
    const modelDialog = page.getByRole("dialog", { name: "切换模型" });
    await expect(modelDialog).toBeVisible();
    const modelDialogBox = await modelDialog.boundingBox();
    const closeModelBtnBox = await modelDialog.getByRole("button", { name: "关闭模型切换面板" }).boundingBox();
    expect(modelDialogBox && closeModelBtnBox && scrollerBoxAt880).toBeTruthy();
    if (modelDialogBox && closeModelBtnBox && scrollerBoxAt880) {
      expect(modelDialogBox.x).toBeGreaterThanOrEqual(scrollerBoxAt880.x - 0.5);
      expect(modelDialogBox.x + modelDialogBox.width).toBeLessThanOrEqual(
        scrollerBoxAt880.x + scrollerBoxAt880.width + 0.5,
      );
      expect(closeModelBtnBox.x + closeModelBtnBox.width).toBeLessThanOrEqual(
        scrollerBoxAt880.x + scrollerBoxAt880.width + 0.5,
      );
    }
    await assertNoWorkbenchHorizontalOverflow(page, { expectWindowsCloseFlush: true });
    await saveAcceptanceScreenshot(page, testInfo, "t087-narrow-880-model-switcher-light.png");
    await page.keyboard.press("Escape");

    await page.getByRole("button", { name: "绑定会话工作区" }).click();
    const wsDialog = page.getByRole("dialog", { name: "会话工作区" });
    await expect(wsDialog).toBeVisible();
    const wsDialogBox = await wsDialog.boundingBox();
    if (wsDialogBox && scrollerBoxAt880) {
      expect(wsDialogBox.x).toBeGreaterThanOrEqual(scrollerBoxAt880.x - 0.5);
      expect(wsDialogBox.x + wsDialogBox.width).toBeLessThanOrEqual(
        scrollerBoxAt880.x + scrollerBoxAt880.width + 0.5,
      );
    }
    await assertNoWorkbenchHorizontalOverflow(page, { expectWindowsCloseFlush: true });
    await page.keyboard.press("Escape");

    // 规则 ③：窄屏下点击 TitleBar「展开侧栏」互斥收起右栏。
    await page.getByRole("button", { name: "展开侧栏" }).click();
    await expect(getSidebar(page)).toBeVisible();
    await expect(pane).toHaveCount(0);
    await assertNoWorkbenchHorizontalOverflow(page, { expectWindowsCloseFlush: true });

    // 规则 ①：窄屏下手动展开右栏互斥收折左栏。
    await page.getByRole("button", { name: "展开右侧面板" }).click();
    await expect(getSidebar(page)).toHaveCount(0);
    await expect(pane).toBeVisible();
    await assertNoWorkbenchHorizontalOverflow(page, { expectWindowsCloseFlush: true });

    expectNoRuntimeErrors(errors);
  });

  test("宽屏工作列放宽至 1000px，窄中栏长模型与工作区名下发送按钮保持正圆且零溢出", async ({ page }) => {
    const errors = trackPageErrors(page);
    const now = Date.now();
    await page.setViewportSize({ width: 1920, height: 800 });
    await installTauriMock(page, {
      platform: "windows",
      apiKeyConfigured: true,
      runtimeStatus: {
        activeModel: "claude-sonnet-4-5-20250929-extended-thinking",
        reasoningEffort: "high",
      },
      initialSessions: [
        {
          id: "sess-width-check",
          title: "宽窄布局核验",
          model: "claude-sonnet-4-5-20250929-extended-thinking",
          workspaceRoot: "C:\\workspace\\super-long-workspace-directory-name",
          approvalMode: "auto_edit",
          createdAtMs: now - 5_000,
          updatedAtMs: now,
          isActive: false,
        },
      ],
      initialMessages: {
        "sess-width-check": [
          {
            id: "msg-user-1",
            role: "user",
            content: "检查宽屏与窄栏下的排版和输入舱几何约束。",
            createdAtMs: now - 4_000,
          },
          {
            id: "msg-assistant-1",
            role: "assistant",
            content: "已收到，检查消息流与输入舱容器宽度。",
            createdAtMs: now - 3_000,
            status: "completed",
          },
        ],
      },
    });

    await page.goto("/?rightPanePreview=1");
    const transcript = getTranscript(page);
    await expect(transcript).toBeVisible();

    // 宽屏（1920px）下工作列收敛在 1000px 上限。
    const wideBox = await transcript.boundingBox();
    expect(wideBox).not.toBeNull();
    expect(Math.abs((wideBox?.width ?? 0) - 1000)).toBeLessThanOrEqual(1);
    await assertNoWorkbenchHorizontalOverflow(page, { expectWindowsCloseFlush: true });

    // 880×560 + 右栏展开 -> 中栏压至 420px：长模型名 + 思考标签 + 长工作区名均在表单内自适应截断，
    // 发送按钮保持 32×32 正圆，不压扁、不溢出。
    await page.getByRole("button", { name: "展开右侧面板" }).click();
    await page.setViewportSize({ width: 880, height: 560 });
    await expect(getSidebar(page)).toHaveCount(0);

    const form = page.locator("main form");
    const modelBtn = form.getByRole("button", { name: /模型配置/ });
    const wsBtn = form.getByRole("button", { name: /当前工作区/ });
    const sendBtn = form.getByRole("button", { name: "发送" });

    const [formBox, modelBox, wsBox, sendBox] = await Promise.all([
      form.boundingBox(),
      modelBtn.boundingBox(),
      wsBtn.boundingBox(),
      sendBtn.boundingBox(),
    ]);
    expect(formBox && modelBox && wsBox && sendBox).toBeTruthy();
    if (formBox && modelBox && wsBox && sendBox) {
      expect(Math.abs(sendBox.width - 32)).toBeLessThanOrEqual(1);
      expect(Math.abs(sendBox.height - 32)).toBeLessThanOrEqual(1);
      expect(modelBox.x).toBeGreaterThanOrEqual(formBox.x);
      expect(wsBox.x).toBeGreaterThanOrEqual(modelBox.x + modelBox.width - 0.5);
      expect(sendBox.x).toBeGreaterThanOrEqual(wsBox.x + wsBox.width - 0.5);
      expect(sendBox.x + sendBox.width).toBeLessThanOrEqual(formBox.x + formBox.width + 0.5);
    }

    // 420px 窄栏下 @container 收紧工作列内边距至 16px，打开模型切换浮层左栏收紧至 140px。
    const narrowPaddingLeft = await transcript.evaluate((el) =>
      Number.parseFloat(getComputedStyle(el).paddingLeft),
    );
    expect(narrowPaddingLeft).toBe(16);
    await modelBtn.click();
    const narrowModelDialog = page.getByRole("dialog", { name: "切换模型" });
    await expect(narrowModelDialog).toBeVisible();
    const modelNavBox = await narrowModelDialog
      .getByRole("navigation", { name: "模型分类与服务商" })
      .boundingBox();
    expect(modelNavBox).not.toBeNull();
    expect(Math.abs((modelNavBox?.width ?? 0) - 140)).toBeLessThanOrEqual(1);
    await page.keyboard.press("Escape");
    await assertNoWorkbenchHorizontalOverflow(page, { expectWindowsCloseFlush: true });

    // 极端窄视口（左栏 220px + 主画布 334px < 420px）：中栏贴齐主画布且零横向裁切溢出。
    await page.getByRole("button", { name: "展开侧栏" }).click();
    await page.setViewportSize({ width: 560, height: 560 });
    await expect(getSidebar(page)).toBeVisible();
    await assertNoWorkbenchHorizontalOverflow(page, { expectWindowsCloseFlush: true });

    expectNoRuntimeErrors(errors);
  });

  test("T-087 切设置页与多模块切换保持右栏挂载状态，并核验暗色模式视觉与零溢出", async ({
    page,
  }, testInfo) => {
    const errors = trackPageErrors(page);
    await page.setViewportSize({ width: 1400, height: 860 });
    await installTauriMock(page, {
      platform: "windows",
      apiKeyConfigured: true,
    });

    await page.goto("/?rightPanePreview=multi");
    await page.getByRole("button", { name: "展开右侧面板" }).click();

    const pane = page.getByRole("complementary", { name: "右侧工作面板" });
    await expect(pane.getByRole("tablist", { name: "工作面板模块" })).toBeVisible();

    const termInput = pane.getByLabel("终端保活校验输入");
    await termInput.fill("keep-alive-terminal-state");

    // 切换至预览模块再切回终端，局部输入状态均保留。
    await pane.getByRole("tab", { name: "预览" }).click();
    const previewInput = pane.getByLabel("预览保活校验输入");
    await previewInput.fill("keep-alive-preview-state");
    await pane.getByRole("tab", { name: "终端" }).click();
    await expect(termInput).toHaveValue("keep-alive-terminal-state");

    // 切入设置页切换为深色外观并返回对话：右栏仍保持展开且局部输入状态完整保留。
    await openSettingsTab(page, "通用");
    await expect(getSidebar(page)).toHaveCount(0);
    await expect(page.getByRole("complementary", { name: "右侧工作面板" })).toHaveCount(0);
    await switchTheme(page, "深色");
    await expect(page.locator("html")).toHaveAttribute("data-theme", "dark");

    await page.getByRole("button", { name: "返回对话" }).click();
    await expect(pane).toBeVisible();
    await expect(termInput).toHaveValue("keep-alive-terminal-state");
    await assertNoWorkbenchHorizontalOverflow(page, { expectWindowsCloseFlush: true });
    await settleTransitions(page);
    await saveAcceptanceScreenshot(page, testInfo, "t087-three-column-1280-dark.png");

    // 收起右栏再重新展开，已挂载模块状态同样不丢失。
    await page.keyboard.press("Control+j");
    await expect(pane).toHaveCount(0);
    await page.keyboard.press("Control+j");
    await expect(pane).toBeVisible();
    await expect(termInput).toHaveValue("keep-alive-terminal-state");

    expectNoRuntimeErrors(errors);
  });

  test("T-090 / T-093 右栏全局用户终端：多标签新建/键入回显/清屏/关闭、跨会话可见、顶栏呼吸点与键盘焦点隔离", async ({
    page,
  }) => {
    const errors = trackPageErrors(page);
    const now = Date.now();
    await page.setViewportSize({ width: 1400, height: 860 });
    await installTauriMock(page, {
      platform: "windows",
      apiKeyConfigured: true,
      initialSessions: [
        {
          id: "sess-term-a",
          title: "终端联调会话",
          model: "claude-sonnet-4-5",
          workspaceRoot: "C:\\Users\\demo\\zach-agent",
          approvalMode: "auto_edit",
          createdAtMs: now - 2_000,
          updatedAtMs: now,
          isActive: false,
        },
        {
          id: "sess-term-b",
          title: "隔离对照会话",
          model: "claude-sonnet-4-5",
          approvalMode: "auto_edit",
          createdAtMs: now - 5_000,
          updatedAtMs: now - 4_000,
          isActive: false,
        },
      ],
      initialMessages: {
        "sess-term-a": [
          { id: "m-a1", role: "user", content: "运行本地验证", createdAtMs: now - 1_500 },
          {
            id: "m-a2",
            role: "assistant",
            content: "已启动后台终端检查。",
            createdAtMs: now - 1_000,
            status: "completed",
          },
        ],
        "sess-term-b": [
          { id: "m-b1", role: "user", content: "对照消息", createdAtMs: now - 4_500 },
          {
            id: "m-b2",
            role: "assistant",
            content: "该会话同样可见全局用户终端。",
            createdAtMs: now - 4_000,
            status: "completed",
          },
        ],
      },
      initialTerminals: [
        {
          terminalId: "term-user-a",
          shellKind: "pwsh",
          cwd: "C:\\Users\\demo\\zach-agent",
          cwdTrust: "verified",
          cols: 80,
          rows: 24,
          commandState: { kind: "running", commandId: "cmd-1", startedAtMs: now - 500 },
          alternateScreen: false,
          awaitingInput: false,
        },
      ],
      initialTerminalReplay: {
        "term-user-a":
          "\x1b[1;32m➜\x1b[0m  \x1b[36mzach-agent\x1b[0m \x1b[90mgit:(\x1b[31mmain\x1b[90m)\x1b[0m bun run test\r\n\x1b[32m✓\x1b[0m running test suite...\r\n",
      },
      sendPlans: [
        {
          kind: "stream",
          sessionId: "sess-term-a",
          runId: "run-term-focus",
          chunks: [{ delayMs: 10, delta: "正在生成对比说明..." }],
          holdOpen: true,
        },
      ],
    });

    await page.goto("/");
    await expect(page.getByText("已启动后台终端检查。")).toBeVisible();

    // 冷启动右栏收起、未主动创建新终端，且运行中全局终端点亮顶栏 6px 呼吸点。
    const toggleBtn = page.getByRole("button", { name: "展开右侧面板" });
    await expect(toggleBtn).toBeVisible();
    await expect(toggleBtn.getByLabel("右侧面板有活跃任务")).toBeVisible();
    await expect(page.locator("[data-right-pane]")).toHaveCount(0);
    expect(await readInvokedCommands(page)).not.toContain("terminal_create");

    // 展开右栏：直接展示既有用户终端标签与运行中呼吸点，不重复新建。
    await toggleBtn.click();
    const pane = page.getByRole("complementary", { name: "右侧工作面板" });
    await expect(pane).toBeVisible();
    await expect(page.locator("[data-titlebar-workspace]")).toHaveCount(0);
    await expect(pane.locator("[data-terminal-footer]")).toHaveCount(0);
    await expect(pane.locator('[data-terminal-tab="term-user-a"]')).toBeVisible();
    await expect(pane.getByLabel("运行中")).toBeVisible();
    await expect(pane.locator('[data-terminal-viewport="term-user-a"] .xterm')).toBeVisible();

    // 点击「新建终端」创建第二个全局用户终端，聚焦并真实键入命令 + Enter 验证回显。
    await pane.getByRole("button", { name: "新建终端" }).click();
    const userViewport = pane.locator(
      '[data-terminal-viewport][data-terminal-active="true"]:not([data-terminal-viewport="term-user-a"])',
    );
    await expect(userViewport).toBeVisible();
    await userViewport.click();
    await page.keyboard.type("echo hello-t090");
    await page.keyboard.press("Enter");
    await expect(userViewport.locator(".xterm")).toContainText("hello-t090");

    // 清屏按钮可正常触发。
    await pane.getByRole("button", { name: "清空终端屏幕" }).click();

    // 流式对话运行期间，焦点在终端内按 Escape 不得触发全局对话停止，按 Ctrl+J 正常收起右栏。
    await sendChatMessage(page, "请保持流式输出以验证焦点隔离");
    await expect(page.getByText("正在生成对比说明...")).toBeVisible();
    await expect(page.getByRole("button", { name: "停止生成" })).toBeVisible();

    await userViewport.click();
    await page.keyboard.press("Escape");
    await expect(page.getByRole("button", { name: "停止生成" })).toBeVisible();
    expect((await readInvokedCommands(page)).filter((c) => c === "cancel_run")).toHaveLength(0);

    await page.keyboard.press("Control+j");
    await expect(pane).toHaveCount(0);
    await page.keyboard.press("Control+j");
    await expect(pane).toBeVisible();

    await finishMockRun(page, "run-term-focus", "completed");
    await expect(page.getByRole("button", { name: "停止生成" })).toHaveCount(0);

    // 切换至另一会话：全局用户终端跨会话保持可见，顶栏呼吸点保持点亮。
    await getSidebar(page).getByRole("button", { name: "隔离对照会话", exact: true }).click();
    await expect(page.getByText("该会话同样可见全局用户终端。")).toBeVisible();
    await expect(pane.locator('[data-terminal-tab="term-user-a"]')).toBeVisible();
    await expect(page.getByRole("button", { name: "收起右侧面板" }).getByLabel("右侧面板有活跃任务")).toBeVisible();

    await getSidebar(page).getByRole("button", { name: "终端联调会话", exact: true }).click();
    await expect(pane.locator('[data-terminal-tab="term-user-a"]')).toBeVisible();

    // 收到终端退出事件后呼吸点熄灭；关闭新建的标签调用 terminal_close。
    await emitMockTerminalRegistryEvent(page, {
      kind: "exited",
      terminalId: "term-user-a",
      exitCode: 0,
    });
    await expect(pane.getByLabel("已退出（0）")).toBeVisible();

    const userTab = pane.locator('[data-terminal-tab]:not([data-terminal-tab="term-user-a"])');
    await expect(userTab).toHaveCount(1);
    await userTab.getByRole("button", { name: /^关闭终端/ }).click();
    await expect(userTab).toHaveCount(0);

    const invoked = await readInvokedCommands(page);
    expect(invoked).toContain("terminal_create");
    expect(invoked).toContain("terminal_attach");
    expect(invoked).toContain("terminal_write_input");
    expect(invoked).toContain("terminal_close");
    await assertNoWorkbenchHorizontalOverflow(page, { expectWindowsCloseFlush: true });
    expectNoRuntimeErrors(errors);
  });
});

for (const scheme of DUAL_SCHEMES) {
  test.describe(`T-090 内置终端亮暗双模式视觉验收（${scheme}）`, () => {
    test.use({ colorScheme: scheme });

    test("macOS Zsh 风格终端面与主题同步、热切换及整窗零溢出", async ({ page }, testInfo) => {
      const errors = trackPageErrors(page);
      const now = Date.now();
      await page.setViewportSize({ width: 1440, height: 860 });
      await installTauriMock(page, {
        platform: "windows",
        apiKeyConfigured: true,
        initialSessions: [
          {
            id: "sess-visual",
            title: "内置终端主题验收",
            model: "claude-sonnet-4-5",
            workspaceRoot: "C:\\Users\\demo\\zach-agent",
            approvalMode: "auto_edit",
            createdAtMs: now - 3_000,
            updatedAtMs: now,
            isActive: false,
          },
        ],
        initialMessages: {
          "sess-visual": [
            { id: "v-1", role: "user", content: "检查当前分支与测试门禁", createdAtMs: now - 2_000 },
            {
              id: "v-2",
              role: "assistant",
              content: "右侧终端已连接本地工作区，可直接查看 ANSI 彩色输出与运行交互命令。",
              createdAtMs: now - 1_000,
              status: "completed",
            },
          ],
        },
        initialTerminals: [
          {
            terminalId: "term-zsh-1",
            shellKind: "zsh",
            cwd: "/Users/demo/zach-agent",
            cwdTrust: "verified",
            cols: 64,
            rows: 30,
            commandState: { kind: "idle" },
            alternateScreen: false,
            awaitingInput: false,
          },
          {
            terminalId: "term-pwsh-2",
            shellKind: "pwsh",
            cwd: "/Users/demo/zach-agent",
            cwdTrust: "verified",
            cols: 64,
            rows: 30,
            commandState: { kind: "running", commandId: "cmd-visual", startedAtMs: now - 400 },
            alternateScreen: false,
            awaitingInput: false,
          },
        ],
        initialTerminalReplay: {
          "term-zsh-1": [
            "\x1b[1;32m➜\x1b[0m  \x1b[36mzach-agent\x1b[0m \x1b[90mgit:(\x1b[31mtask/T-090\x1b[90m)\x1b[0m git status -sb\r\n",
            "\x1b[32m## task/T-090-terminal-pane-ui\x1b[0m\r\n",
            "\x1b[33m M\x1b[0m src/styles.css\r\n",
            "\x1b[32m A\x1b[0m src/features/terminal/XtermViewport.tsx\r\n",
            "\r\n",
            "\x1b[1;32m➜\x1b[0m  \x1b[36mzach-agent\x1b[0m \x1b[90mgit:(\x1b[31mtask/T-090\x1b[90m)\x1b[0m bun run test\r\n",
            "\x1b[32m✓\x1b[0m \x1b[90msrc/test/design-tokens.test.ts\x1b[0m \x1b[36m(131 tests)\x1b[0m\r\n",
            "\x1b[32m✓\x1b[0m \x1b[90msrc/features/terminal/terminal-logic.test.ts\x1b[0m \x1b[36m(7 tests)\x1b[0m\r\n",
            "\r\n",
            "\x1b[1;32m➜\x1b[0m  \x1b[36mzach-agent\x1b[0m \x1b[90mgit:(\x1b[31mtask/T-090\x1b[90m)\x1b[0m ",
          ].join(""),
          "term-pwsh-2":
            "\x1b[1;32m➜\x1b[0m  \x1b[36mzach-agent\x1b[0m cargo test --workspace\r\n\x1b[33mCompiling\x1b[0m terminal-pty v0.1.0\r\n",
        },
      });

      await page.goto("/");
      await expect(page.getByText("右侧终端已连接本地工作区")).toBeVisible();
      await page.getByRole("button", { name: "展开右侧面板" }).click();

      const viewport = page.locator('[data-terminal-viewport="term-zsh-1"]');
      await expect(viewport).toBeVisible();
      await expect(viewport.locator(".xterm")).toContainText("git status -sb");

      const expectedBg = scheme === "dark" ? "rgb(18, 21, 28)" : "rgb(241, 244, 248)";
      const actualBg = await viewport.evaluate((el) => window.getComputedStyle(el).backgroundColor);
      expect(actualBg).toBe(expectedBg);

      // 校验真实 Chromium 级联结果（覆写 xterm.css 默认黑底与运行期注入的 <style> 滑块样式）。
      const xtermMetrics = await viewport.evaluate((el) => {
        const vp = el.querySelector(".xterm-viewport");
        const track = el.querySelector(".xterm-scrollable-element > .scrollbar.vertical");
        const slider = track?.querySelector(":scope > .slider");
        if (!vp || !track || !slider) return null;
        const vpStyle = window.getComputedStyle(vp);
        const trackStyle = window.getComputedStyle(track);
        const sliderStyle = window.getComputedStyle(slider);
        return {
          vpBg: vpStyle.backgroundColor,
          vpOverflowY: vpStyle.overflowY,
          trackWidth: trackStyle.width,
          sliderWidth: sliderStyle.width,
          sliderRadius: sliderStyle.borderRadius,
          sliderClip: sliderStyle.backgroundClip,
          sliderBorderWidth: sliderStyle.borderLeftWidth,
          trackRightGap: el.getBoundingClientRect().right - track.getBoundingClientRect().right,
        };
      });
      expect(xtermMetrics).toEqual({
        vpBg: "rgba(0, 0, 0, 0)",
        vpOverflowY: "hidden",
        trackWidth: "11px",
        sliderWidth: "11px",
        sliderRadius: "9999px",
        sliderClip: "padding-box",
        sliderBorderWidth: "3px",
        trackRightGap: 0,
      });

      await assertNoWorkbenchHorizontalOverflow(page, { expectWindowsCloseFlush: true });
      await settleTransitions(page);
      await saveAcceptanceScreenshot(page, testInfo, `t090-terminal-pane-1440-${scheme}.png`);

      // 切换到底部停靠，自动恢复被动收折左栏并采集 1280×800 底部宽幅终端视觉验收图，随后切回右侧。
      await page.setViewportSize({ width: 1280, height: 800 });
      await page.getByRole("button", { name: "停靠到底部" }).click();
      await expect(getSidebar(page)).toBeVisible();
      await assertNoWorkbenchHorizontalOverflow(page, { expectWindowsCloseFlush: true });
      await settleTransitions(page);
      await saveAcceptanceScreenshot(page, testInfo, `t090-terminal-bottom-1280-${scheme}.png`);
      await page.setViewportSize({ width: 1440, height: 860 });
      await page.getByRole("button", { name: "停靠到右侧" }).click();

      // 在线切换对立主题并返回对话：验证已有终端实时热更新底色且未重载丢失内容。
      await openSettingsTab(page, "通用");
      await switchTheme(page, scheme === "dark" ? "浅色" : "深色");
      await page.getByRole("button", { name: "返回对话" }).click();

      const toggledBg = scheme === "dark" ? "rgb(241, 244, 248)" : "rgb(18, 21, 28)";
      await expect(viewport).toBeVisible();
      const updatedBg = await viewport.evaluate((el) => window.getComputedStyle(el).backgroundColor);
      expect(updatedBg).toBe(toggledBg);
      await expect(viewport.locator(".xterm")).toContainText("git status -sb");

      expectNoRuntimeErrors(errors);
    });

    test("T-093 / T-094 对话内嵌终端样式（亮暗双模式 + ANSI 色彩 + \\r 折叠）与全局用户终端面板相互独立", async ({
      page,
    }, testInfo) => {
      const errors = trackPageErrors(page);
      const now = Date.now();
      await page.setViewportSize({ width: 1440, height: 860 });
      await installTauriMock(page, {
        platform: "windows",
        apiKeyConfigured: true,
        initialSessions: [
          {
            id: "sess-link",
            title: "命令内联与用户终端联调",
            model: "claude-sonnet-4-5",
            workspaceRoot: "C:\\Users\\demo\\zach-agent",
            approvalMode: "auto_edit",
            createdAtMs: now - 5_000,
            updatedAtMs: now,
            isActive: false,
          },
          {
            id: "sess-other",
            title: "跨会话终端保活对照",
            model: "claude-sonnet-4-5",
            approvalMode: "auto_edit",
            createdAtMs: now - 8_000,
            updatedAtMs: now - 7_000,
            isActive: false,
          },
        ],
        initialMessages: {
          "sess-other": [
            { id: "m-o1", role: "user", content: "检查跨会话终端状态", createdAtMs: now - 7_500 },
            {
              id: "m-o2",
              role: "assistant",
              content: "全局用户终端应继续保持连接与可见。",
              createdAtMs: now - 7_000,
              status: "completed",
            },
          ],
          "sess-link": [
            { id: "m-1", role: "user", content: "运行本地测试并查看终端", createdAtMs: now - 4_000 },
            {
              id: "m-2",
              role: "assistant",
              content: "测试已完成，可在步骤中展开查看结果。",
              createdAtMs: now - 3_000,
              status: "completed",
              steps: [
                {
                  id: "run-hist:step:0",
                  stepIndex: 0,
                  model: "claude-sonnet-4-5",
                  durationMs: 420,
                  status: "completed",
                  toolCalls: [
                    {
                      toolUseId: "tu-hist",
                      toolName: "exec",
                      arguments: { command: "cargo test -p terminal-pty" },
                      output: {
                        content: [
                          {
                            type: "text",
                            text: "exit 0\ntest result: ok. 26 passed",
                          },
                        ],
                        isError: false,
                        displayText: "\x1b[1;32mtest result: ok.\x1b[0m \x1b[36m26 passed\x1b[0m",
                      },
                      durationMs: 310,
                      status: "completed",
                    },
                  ],
                },
                {
                  id: "run-hist:step:1",
                  stepIndex: 1,
                  model: "claude-sonnet-4-5",
                  durationMs: 120,
                  text: "测试已完成，可在步骤中展开查看结果。",
                  toolCalls: [],
                  status: "completed",
                },
              ],
            },
          ],
        },
        initialTerminals: [
          {
            terminalId: "term-user-1",
            shellKind: "pwsh",
            cwd: "C:\\Users\\demo\\zach-agent",
            cwdTrust: "verified",
            cols: 64,
            rows: 30,
            commandState: { kind: "running", commandId: "cmd-dev", startedAtMs: now - 3_000 },
            alternateScreen: false,
            awaitingInput: false,
          },
        ],
        initialTerminalReplay: {
          "term-user-1":
            "\x1b[1;32m➜\x1b[0m  \x1b[36mzach-agent\x1b[0m bun run dev\r\n\x1b[32mVITE v6.0\x1b[0m ready on http://localhost:5173\r\n",
        },
        sendPlans: [
          {
            kind: "stream",
            sessionId: "sess-link",
            runId: "run-live-exec",
            chunks: [],
            holdOpen: true,
          },
        ],
      });

      await page.goto("/");
      await expect(page.getByText("测试已完成，可在步骤中展开查看结果。")).toBeVisible();

      const expectedTerminalBg = scheme === "dark" ? "rgb(18, 21, 28)" : "rgb(241, 244, 248)";

      // 1. 冷启动右栏默认收起，活跃用户终端点亮顶栏呼吸点。
      await expect(page.locator("[data-right-pane]")).toHaveCount(0);
      await expect(
        page.getByRole("button", { name: "展开右侧面板" }).getByLabel("右侧面板有活跃任务"),
      ).toBeVisible();

      // 2. 展开历史步骤中的 terminal_exec：呈现与真终端同底色/同字体/同排版标尺的内嵌只读终端面、快捷复制与安全 ANSI 色彩，
      //    同时触发行在展开态视觉收口重复命令（保留完整可访问名），收起后恢复可见。
      await page.getByRole("button", { name: /已完成 2 步/ }).click();
      const histExecRow = page.getByRole("button", { name: /^运行 cargo test -p terminal-pty/ });
      const histExecTarget = histExecRow.getByText("cargo test -p terminal-pty", { exact: true });
      const collapsedTargetBox = await histExecTarget.boundingBox();
      expect(collapsedTargetBox?.width ?? 0).toBeGreaterThan(20);
      await histExecRow.click();
      const expandedTargetBox = await histExecTarget.boundingBox();
      expect(expandedTargetBox?.width ?? 0).toBeLessThanOrEqual(1);
      expect(expandedTargetBox?.height ?? 0).toBeLessThanOrEqual(1);
      await expect(histExecRow).toHaveAccessibleName(/^运行 cargo test -p terminal-pty/);
      await histExecRow.click();
      const restoredTargetBox = await histExecTarget.boundingBox();
      expect(restoredTargetBox?.width ?? 0).toBeGreaterThan(20);
      await histExecRow.click();
      const histInline = page.locator("[data-inline-terminal]").first();
      await expect(histInline).toBeVisible();
      await expect(histInline.locator("[data-inline-terminal-prompt]")).toHaveText(
        "PS C:\\Users\\demo\\zach-agent>",
      );
      await expect(histInline).toContainText("cargo test -p terminal-pty");
      await expect(histInline.locator('[data-cmd-token="cmdlet"]')).toHaveText("cargo");
      await expect(histInline).not.toContainText("退出码 0");
      await expect(histInline).toContainText("test result: ok. 26 passed");
      await expect(histInline).not.toContainText("exec");
      await expect(histInline).not.toContainText("\x1b");
      await expect(histInline.locator("[data-ansi-styled]").first()).toHaveText("test result: ok.");
      await expect(histInline.getByRole("button", { name: "复制命令" })).toBeVisible();
      const histStyle = await histInline.evaluate((el) => {
        const vp = el.querySelector("[data-inline-terminal-viewport]") ?? el;
        const computed = window.getComputedStyle(vp);
        return {
          bg: window.getComputedStyle(el).backgroundColor,
          fontSize: computed.fontSize,
          lineHeight: computed.lineHeight,
        };
      });
      const histBg = histStyle.bg;
      expect(histBg).toBe(expectedTerminalBg);
      expect(histStyle.fontSize).toBe("13px");
      expect(Number.parseFloat(histStyle.lineHeight)).toBeCloseTo(19.5, 0);
      await expect(page.locator("[data-open-terminal]")).toHaveCount(0);

      // 3. 发起新轮次执行 exec：流式输出折叠 \r 并保留 ANSI 色彩，不自动弹开右栏也不生成 Agent 标签。
      await sendChatMessage(page, "再执行一次单元测试");
      await emitMockEvent(page, "run-live-exec", {
        sessionId: "sess-link",
        runId: "run-live-exec",
        seq: 10,
        type: "step_started",
        stepIndex: 0,
        model: "claude-sonnet-4-5",
      });
      await emitMockEvent(page, "run-live-exec", {
        sessionId: "sess-link",
        runId: "run-live-exec",
        seq: 11,
        type: "tool_call_started",
        stepIndex: 0,
        toolUseId: "tu-live",
        toolName: "exec",
        arguments: { command: "cargo test -p security-redact" },
      });
      await emitMockEvent(page, "run-live-exec", {
        sessionId: "sess-link",
        runId: "run-live-exec",
        seq: 12,
        type: "tool_output_delta",
        stepIndex: 0,
        toolUseId: "tu-live",
        channel: "stdout",
        text: "Compiling 50%\r\x1b[32mrunning 18 tests\x1b[0m\nall passed\n",
      });

      const pane = page.getByRole("complementary", { name: "右侧工作面板" });
      await expect(pane).toHaveCount(0);
      const livePre = page.locator("[data-live-output]");
      await expect(livePre).toContainText("running 18 tests");
      await expect(livePre).not.toContainText("Compiling 50%");
      await expect(livePre.locator("[data-ansi-styled]").first()).toHaveText("running 18 tests");

      await emitMockEvent(page, "run-live-exec", {
        sessionId: "sess-link",
        runId: "run-live-exec",
        seq: 13,
        type: "tool_call_finished",
        stepIndex: 0,
        toolUseId: "tu-live",
        toolName: "exec",
        output: {
          content: [{ type: "text", text: "exit 0\nrunning 18 tests\nall passed" }],
          isError: false,
          displayText: "\x1b[32mrunning 18 tests\x1b[0m\nall passed",
        },
        durationMs: 180,
      });
      await finishMockRun(page, "run-live-exec", "completed");

      // 4. 手动展开右栏：仅展示用户的全局终端，不含任何 Agent 临时标签，且内嵌终端与右侧真终端像素级同底色。
      await emitMockTerminalRegistryEvent(page, {
        kind: "updated",
        session: {
          terminalId: "term-user-1",
          shellKind: "pwsh",
          cwd: "C:\\Users\\demo\\zach-agent",
          cwdTrust: "verified",
          cols: 64,
          rows: 30,
          commandState: { kind: "running", commandId: "cmd-dev", startedAtMs: now - 3_000 },
          alternateScreen: false,
          awaitingInput: true,
        },
      });
      await page.getByRole("button", { name: "展开右侧面板" }).click();
      await expect(pane).toBeVisible();
      await expect(pane.locator("[data-terminal-tab]")).toHaveCount(1);
      await expect(
        pane.locator('[data-terminal-tab="term-user-1"]').getByLabel("等待输入"),
      ).toBeVisible();
      const realViewport = pane.locator('[data-terminal-viewport="term-user-1"]');
      await expect(realViewport.locator(".xterm")).toContainText("VITE v6.0");
      const realBg = await realViewport.evaluate((el) => window.getComputedStyle(el).backgroundColor);
      expect(realBg).toBe(histBg);

      await assertNoWorkbenchHorizontalOverflow(page, { expectWindowsCloseFlush: true });
      await settleTransitions(page);
      await saveAcceptanceScreenshot(page, testInfo, `t094-inline-and-user-terminal-1440-${scheme}.png`);

      // 4b. 切换至另一会话与新建空白会话：全局用户终端标签与输出保持可见不断开。
      await getSidebar(page).getByRole("button", { name: "跨会话终端保活对照", exact: true }).click();
      await expect(page.getByText("全局用户终端应继续保持连接与可见。")).toBeVisible();
      await expect(pane.locator('[data-terminal-tab="term-user-1"]')).toBeVisible();
      await expect(realViewport.locator(".xterm")).toContainText("VITE v6.0");

      await getSidebar(page).getByRole("button", { name: "新建会话" }).click();
      await expect(pane.locator('[data-terminal-tab="term-user-1"]')).toBeVisible();
      await expect(realViewport.locator(".xterm")).toContainText("VITE v6.0");

      // 5. < 1320px 窄屏展开右栏自动收折左栏且整窗零溢出。
      await page.getByRole("button", { name: "收起右侧面板" }).click();
      await expect(pane).toHaveCount(0);
      await page.setViewportSize({ width: 1280, height: 800 });
      await expect(getSidebar(page)).toBeVisible();
      await page.getByRole("button", { name: "展开右侧面板" }).click();
      await expect(pane).toBeVisible();
      await expect(getSidebar(page)).toHaveCount(0);
      await assertNoWorkbenchHorizontalOverflow(page, { expectWindowsCloseFlush: true });

      expectNoRuntimeErrors(errors);
    });
  });
}
