import { expect, test } from "@playwright/test";

import {
  expectNoRuntimeErrors,
  getSidebar,
  getTranscript,
  openSettingsTab,
  settleTransitions,
  switchTheme,
  trackPageErrors,
} from "./helpers";
import { assertNoWorkbenchHorizontalOverflow } from "./layout-invariants";
import { DUAL_SCHEMES, saveAcceptanceScreenshot } from "./screenshot";
import { installTauriMock, readInvokedCommands } from "./tauri-mock";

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
});

for (const scheme of DUAL_SCHEMES) {
  test.describe(`T-090 / T-094 内置终端亮暗双模式视觉验收（${scheme}）`, () => {
    test.use({ colorScheme: scheme });

    test("macOS Zsh 风格终端面与主题同步、热切换、内嵌终端同底色及整窗零溢出", async ({ page }, testInfo) => {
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
                        content: [{ type: "text", text: "exit 0\ntest result: ok. 26 passed" }],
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
                  text: "右侧终端已连接本地工作区，可直接查看 ANSI 彩色输出与运行交互命令。",
                  toolCalls: [],
                  status: "completed",
                },
              ],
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

      const expectedBg = scheme === "dark" ? "rgb(18, 21, 28)" : "rgb(241, 244, 248)";

      // 1. 对话内嵌终端：展开后触发行视觉收口重复命令，且与真终端保持同底色与同排版标尺。
      const turnCapsule = page.getByRole("button", { name: /^已完成 2 步/ });
      await turnCapsule.click();
      const histExecRow = page.getByRole("button", { name: /^运行 cargo test -p terminal-pty/ });
      const histExecTarget = histExecRow.getByText("cargo test -p terminal-pty", { exact: true });
      const collapsedTargetBox = await histExecTarget.boundingBox();
      expect(collapsedTargetBox?.width ?? 0).toBeGreaterThan(20);
      await histExecRow.click();
      const expandedTargetBox = await histExecTarget.boundingBox();
      expect(expandedTargetBox?.width ?? 0).toBeLessThanOrEqual(1);
      expect(expandedTargetBox?.height ?? 0).toBeLessThanOrEqual(1);

      const histInline = page.locator("[data-inline-terminal]").first();
      await expect(histInline).toBeVisible();
      await expect(histInline.locator("[data-ansi-styled]").first()).toHaveText("test result: ok.");
      const histStyle = await histInline.evaluate((el) => {
        const vp = el.querySelector("[data-inline-terminal-viewport]") ?? el;
        const computed = window.getComputedStyle(vp);
        return {
          bg: window.getComputedStyle(el).backgroundColor,
          fontSize: computed.fontSize,
          lineHeight: computed.lineHeight,
        };
      });
      expect(histStyle.bg).toBe(expectedBg);
      expect(histStyle.fontSize).toBe("13px");
      expect(Number.parseFloat(histStyle.lineHeight)).toBeCloseTo(19.5, 0);

      // 2. 展开右栏真终端：校验 xterm 真实 Chromium 级联样式覆写及与内嵌终端像素级同底色。
      await page.getByRole("button", { name: "展开右侧面板" }).click();
      const viewport = page.locator('[data-terminal-viewport="term-zsh-1"]');
      await expect(viewport).toBeVisible();
      await expect(viewport.locator(".xterm")).toContainText("git status -sb");

      const actualBg = await viewport.evaluate((el) => window.getComputedStyle(el).backgroundColor);
      expect(actualBg).toBe(expectedBg);
      expect(actualBg).toBe(histStyle.bg);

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
      await saveAcceptanceScreenshot(page, testInfo, `t094-inline-and-user-terminal-1440-${scheme}.png`);

      await turnCapsule.click();
      await settleTransitions(page);
      await saveAcceptanceScreenshot(page, testInfo, `t090-terminal-pane-1440-${scheme}.png`);

      // 3. 切换到底部停靠采集 1280×800 宽幅终端视觉验收图，随后切回右侧。
      await page.setViewportSize({ width: 1280, height: 800 });
      await page.getByRole("button", { name: "停靠到底部" }).click();
      await expect(getSidebar(page)).toBeVisible();
      await assertNoWorkbenchHorizontalOverflow(page, { expectWindowsCloseFlush: true });
      await settleTransitions(page);
      await saveAcceptanceScreenshot(page, testInfo, `t090-terminal-bottom-1280-${scheme}.png`);
      await page.setViewportSize({ width: 1440, height: 860 });
      await page.getByRole("button", { name: "停靠到右侧" }).click();

      // 4. 在线切换对立主题并返回对话：验证已有终端实时热更新底色且未重载丢失内容。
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
  });
}
