import { expect, test } from "@playwright/test";
import type { Locator, Page } from "@playwright/test";

import type { ChatMessageDto } from "../src/types/ipc-chat";
import { measureChatLayout } from "./layout-invariants";
import { emitMockEvent, finishMockRun, installTauriMock } from "./tauri-mock";
import { DUAL_SCHEMES, saveAcceptanceScreenshot, shouldRunFunctionalScheme } from "./screenshot";

// T-042 主画布贴底跟随与 macOS 风格细滚动条：jsdom 不做布局，这里在真实 Chromium 里核对几何量。
const PARAGRAPH = "这是一段用于撑高对话流的历史回复，包含足够多的文字以便在默认窗口中折行显示。".repeat(3);

function longHistory(turns: number): ChatMessageDto[] {
  const messages: ChatMessageDto[] = [];
  for (let i = 0; i < turns; i += 1) {
    messages.push({
      id: `m-u${i}`,
      role: "user",
      content: `第 ${i + 1} 个问题`,
      createdAtMs: 1_733_100_000_000 + i * 2_000,
    });
    messages.push({
      id: `m-a${i}`,
      role: "assistant",
      content: `第 ${i + 1} 轮回答。\n\n${PARAGRAPH}\n\n${PARAGRAPH}`,
      createdAtMs: 1_733_100_001_000 + i * 2_000,
      status: "completed",
    });
  }
  return messages;
}

// 历史回合含多步已完成步骤：加载后整轮收起，步头 Token 组带 sr-only 的 ↑/↓ 标签（position: absolute）。
function collapsedStepsHistory(): ChatMessageDto[] {
  const steps = Array.from({ length: 10 }, (_, i) => ({
    id: `run-c:step:${i}`,
    stepIndex: i,
    model: "claude-sonnet-4-5",
    durationMs: 1200,
    stopReason: { kind: i === 9 ? ("end_turn" as const) : ("tool_use" as const) },
    usage: { inputTokens: 1200 + i, outputTokens: 300 + i },
    text: `第 ${i + 1} 步说明。

${PARAGRAPH}`,
    toolCalls: [],
    status: "completed" as const,
  }));
  return [
    ...longHistory(3),
    { id: "m-uc", role: "user", content: "分步骤检查项目", createdAtMs: 1_733_100_010_000 },
    {
      id: "m-ac",
      role: "assistant",
      content: "检查完成。",
      createdAtMs: 1_733_100_020_000,
      status: "completed",
      usage: { inputTokens: 12_000, outputTokens: 3_000 },
      steps,
    },
  ];
}

function chatScroller(page: Page): Locator {
  return page.locator("main").locator("..");
}

async function distanceToBottom(scroller: Locator): Promise<number> {
  return scroller.evaluate((el) => el.scrollHeight - el.scrollTop - el.clientHeight);
}

async function readThumbColor(locator: Locator): Promise<string> {
  return locator.evaluate((el) =>
    window.getComputedStyle(el).getPropertyValue("--scrollbar-thumb-color").trim(),
  );
}

async function readRootThumbToken(page: Page): Promise<string> {
  return page.evaluate(() =>
    window.getComputedStyle(document.documentElement).getPropertyValue("--scrollbar-thumb").trim(),
  );
}

// 等滚轮平滑滚动动画停下：连续两次相隔 150ms 读到同一 scrollTop。
async function waitForScrollIdle(scroller: Locator): Promise<number> {
  let previous = -1;
  for (;;) {
    const top = await scroller.evaluate((el) => el.scrollTop);
    if (top === previous) return top;
    previous = top;
    await scroller.page().waitForTimeout(150);
  }
}

// 两帧之后 ResizeObserver 回调必然已执行，此时读到的位置才反映贴底逻辑的决定。
async function afterTwoFrames(page: Page): Promise<void> {
  await page.evaluate(
    () => new Promise<void>((resolve) => requestAnimationFrame(() => requestAnimationFrame(() => resolve()))),
  );
}

// T-044：输入舱是悬浮层，滚动中的正文会从它下方 16px 底缝与四边露出半截字。
// 直接比像素：截取"输入舱底边到主画布底边"这一条带，与静止落底（那里天然空白）的同一区域逐字节比对。
async function composerBottomBand(page: Page): Promise<{ band: Buffer; height: number }> {
  const clip = await page.evaluate(() => {
    const main = document.querySelector("main");
    const scroller = main?.parentElement as HTMLElement | undefined;
    const form = main?.querySelector("form") as HTMLElement | undefined;
    if (!scroller || !form) throw new Error("缺少主画布滚动容器或输入舱表单");
    const formRect = form.getBoundingClientRect();
    const scrollerRect = scroller.getBoundingClientRect();
    // 取样带覆盖完整 840px 工作列与两侧留白缝隙，避开画布左缘分隔阴影与右侧滚动条的合成抗锯齿。
    const cornerInset = 12;
    return {
      x: Math.round(scrollerRect.left) + cornerInset,
      y: Math.round(formRect.bottom),
      width: Math.round(scroller.clientWidth) - cornerInset * 2,
      height: Math.round(scrollerRect.bottom) - Math.round(formRect.bottom),
    };
  });
  if (clip.height < 8 || clip.width < 8) {
    throw new Error(`输入舱下方底缝尺寸异常：${JSON.stringify(clip)}`);
  }
  return { band: await page.screenshot({ clip }), height: clip.height };
}

let seq = 100;
async function emitParagraphs(page: Page, count: number): Promise<void> {
  for (let i = 0; i < count; i += 1) {
    await emitMockEvent(page, "run-scroll", {
      sessionId: "sess-long",
      runId: "run-scroll",
      seq: seq++,
      type: "text_delta",
      stepIndex: 0,
      blockIndex: 0,
      delta: `\n\n${PARAGRAPH}`,
    });
  }
}

for (const scheme of DUAL_SCHEMES) {
  test.describe(`对话贴底跟随与细滚动条（${scheme}）`, () => {
    test.use({ colorScheme: scheme });

    if (shouldRunFunctionalScheme(scheme)) {
    test("打开长会话落到底部，流式跟随，上翻解除，回到底部恢复", async ({ page }, testInfo) => {
      const now = Date.now();
      await installTauriMock(page, {
        platform: "windows",
        apiKeyConfigured: true,
        initialSessions: [
          {
            id: "sess-long",
            title: "长对话",
            model: "claude-sonnet-4-5",
            createdAtMs: now - 10_000,
            updatedAtMs: now,
            isActive: false,
          },
        ],
        initialMessages: { "sess-long": longHistory(12) },
        sendPlans: [
          {
            kind: "stream",
            sessionId: "sess-long",
            runId: "run-scroll",
            chunks: [{ delayMs: 10, delta: "开始回答。" }],
            holdOpen: true,
          },
        ],
      });
      await page.goto("/");
      await page.getByRole("button", { name: /长对话/ }).first().click();

      const transcript = page.getByLabel("对话记录");
      await expect(transcript.getByText("第 12 轮回答。")).toBeVisible();
      const scroller = chatScroller(page);
      await expect.poll(() => distanceToBottom(scroller)).toBeLessThanOrEqual(2);

      // 无头 Chromium 默认隐藏滚动条（--hide-scrollbars），轨道宽度无法在此测量；
      // 这里直接核验真实 Chromium 中 CSS 变量悬停驱动、兄弟容器隔离与滚轮活跃态（data-scrolling）显隐。
      const expectedThumbColor = await readRootThumbToken(page);
      expect(expectedThumbColor).not.toBe("");
      expect(expectedThumbColor).not.toBe("transparent");

      const sidebarNav = page.getByRole("navigation", { name: "侧栏" });
      const sidebarListScroller = sidebarNav.locator("ul").locator("../..");
      const scrollerBox = await scroller.boundingBox();
      expect(scrollerBox).not.toBeNull();
      if (!scrollerBox) {
        throw new Error("未找到主滚动容器几何边界");
      }

      // 指针悬停主画布内容区中央（远离右侧滚动条边缘）：主容器显示细滚动条，未悬停的侧栏列表保持透明。
      await page.mouse.move(
        scrollerBox.x + Math.round(scrollerBox.width * 0.4),
        scrollerBox.y + Math.round(scrollerBox.height * 0.4),
      );
      await expect.poll(() => readThumbColor(scroller)).toBe(expectedThumbColor);
      expect(await readThumbColor(sidebarListScroller)).toBe("transparent");

      // 先上翻并立即把指针移出主画布至侧栏左上角：滚轮滚动触发 data-scrolling="true" 保持可见，停滚超时后自动隐藏。
      await page.mouse.wheel(0, -800);
      await page.mouse.move(20, 20);
      await expect.poll(() => distanceToBottom(scroller)).toBeGreaterThan(300);
      await expect(scroller).toHaveAttribute("data-scrolling", "true");
      expect(await readThumbColor(scroller)).toBe(expectedThumbColor);
      await expect(scroller).not.toHaveAttribute("data-scrolling", { timeout: 2500 });
      await expect.poll(() => readThumbColor(scroller)).toBe("transparent");

      const composer = page.getByLabel("输入消息");
      await composer.fill("继续展开说明");
      await composer.press("Enter");
      await expect(transcript.getByText("开始回答。")).toBeVisible();
      await expect.poll(() => distanceToBottom(scroller)).toBeLessThanOrEqual(2);

      await emitParagraphs(page, 4);
      await expect.poll(() => distanceToBottom(scroller)).toBeLessThanOrEqual(2);

      await page.mouse.move(400, 300);
      await scroller.hover();
      await saveAcceptanceScreenshot(page, testInfo, `t042-follow-hover-${scheme}.png`);

      // 上翻后继续增长：视图停在原处，不被拉回。
      await page.mouse.wheel(0, -600);
      await expect.poll(() => distanceToBottom(scroller)).toBeGreaterThan(300);
      const parkedTop = await waitForScrollIdle(scroller);
      const heightBefore = await scroller.evaluate((el) => el.scrollHeight);
      await emitParagraphs(page, 3);
      await expect.poll(() => scroller.evaluate((el) => el.scrollHeight)).toBeGreaterThan(heightBefore + 200);
      await afterTwoFrames(page);
      expect(await scroller.evaluate((el) => el.scrollTop)).toBe(parkedTop);

      // 滚回底部后恢复跟随。
      await page.mouse.wheel(0, 100_000);
      await expect.poll(() => distanceToBottom(scroller)).toBeLessThanOrEqual(2);
      await emitParagraphs(page, 3);
      await expect.poll(() => distanceToBottom(scroller)).toBeLessThanOrEqual(2);

      await finishMockRun(page, "run-scroll", "completed");
    });

    test("收起的历史步骤不在输入舱下方撑出空白滚动区", async ({ page }, testInfo) => {
      const now = Date.now();
      await installTauriMock(page, {
        platform: "windows",
        apiKeyConfigured: true,
        initialSessions: [
          {
            id: "sess-steps",
            title: "多步历史",
            model: "claude-sonnet-4-5",
            createdAtMs: now - 10_000,
            updatedAtMs: now,
            isActive: false,
          },
        ],
        initialMessages: { "sess-steps": collapsedStepsHistory() },
      });
      await page.setViewportSize({ width: 1200, height: 800 });
      await page.goto("/");
      await page.getByRole("button", { name: /多步历史/ }).first().click();
      await expect(page.getByLabel("对话记录").getByText("分步骤检查项目")).toBeVisible();

      const scroller = chatScroller(page);
      await expect.poll(() => distanceToBottom(scroller)).toBeLessThanOrEqual(2);
      // 滚到底时输入舱贴住视口底部（停靠层 sticky bottom-0，16px 底距由阅读列 pb-4 提供），
      // 下方没有空白滚动区，且无横向溢出。
      const layout = await measureChatLayout(page);
      expect(layout.gapBelowComposer).toBeGreaterThanOrEqual(0);
      expect(layout.gapBelowComposer).toBeLessThanOrEqual(20);
      expect(layout.horizontalOverflow).toBeLessThanOrEqual(1);
      await saveAcceptanceScreenshot(page, testInfo, `t042-collapsed-steps-bottom-${scheme}.png`);
    });

    test("指针在实时终端输出区内上滚只滚动内层，主画布保持贴底并继续跟随", async ({ page }) => {
      const now = Date.now();
      const bulkLines = Array.from({ length: 200 }, (_, i) => `compiling module-${i} ... ok
`).join("");
      await installTauriMock(page, {
        platform: "windows",
        apiKeyConfigured: true,
        initialSessions: [
          {
            id: "sess-long",
            title: "长对话",
            model: "claude-sonnet-4-5",
            createdAtMs: now - 10_000,
            updatedAtMs: now,
            isActive: false,
          },
        ],
        initialMessages: { "sess-long": longHistory(6) },
        sendPlans: [
          {
            kind: "stream",
            sessionId: "sess-long",
            runId: "run-scroll",
            chunks: [
              {
                delayMs: 10,
                event: {
                  type: "tool_call_started",
                  stepIndex: 0,
                  toolUseId: "tu-live",
                  toolName: "terminal_exec",
                  arguments: { command: "cargo build", cwd: "crates/agent-core" },
                },
              },
              {
                delayMs: 50,
                event: {
                  type: "tool_output_delta",
                  stepIndex: 0,
                  toolUseId: "tu-live",
                  channel: "stdout",
                  text: bulkLines,
                },
              },
            ],
            holdOpen: true,
          },
        ],
      });
      await page.goto("/");
      await page.getByRole("button", { name: /长对话/ }).first().click();
      const composer = page.getByLabel("输入消息");
      await composer.fill("编译一下");
      await composer.press("Enter");

      const liveOutput = page.locator("[data-live-output]");
      await expect(liveOutput).toContainText("module-199");
      const scroller = chatScroller(page);
      await expect.poll(() => distanceToBottom(scroller)).toBeLessThanOrEqual(2);
      const innerBefore = await liveOutput.evaluate((el) => el.scrollTop);
      expect(innerBefore).toBeGreaterThan(400);

      // 等实时输出自动滚底后的活跃窗口（data-scrolling）自然结束，再将指针悬停到外层主滚动容器内容区（远离内层终端输出框）：
      // 外层显色而未悬停的内层 <pre> 必须保持透明，验证父级悬停不会经 CSS 变量继承泄漏到嵌套滚动容器。
      await expect(liveOutput).not.toHaveAttribute("data-scrolling", { timeout: 2500 });
      const expectedThumbColor = await readRootThumbToken(page);
      const outerBox = await scroller.boundingBox();
      const innerBox = await liveOutput.boundingBox();
      expect(outerBox).not.toBeNull();
      expect(innerBox).not.toBeNull();
      if (outerBox && innerBox) {
        const hoverY = Math.max(outerBox.y + 24, Math.min(outerBox.y + 80, innerBox.y - 24));
        await page.mouse.move(outerBox.x + 120, hoverY);
        await expect.poll(() => readThumbColor(scroller)).toBe(expectedThumbColor);
        expect(await readThumbColor(liveOutput)).toBe("transparent");
      }

      await liveOutput.hover();
      await page.mouse.wheel(0, -150);
      await page.mouse.wheel(0, -150);
      await expect.poll(() => liveOutput.evaluate((el) => el.scrollTop)).toBeLessThan(innerBefore - 100);
      expect(await distanceToBottom(scroller)).toBeLessThanOrEqual(2);
      await expect(page.getByRole("button", { name: /回到底部/ })).toBeHidden();

      const heightBefore = await scroller.evaluate((el) => el.scrollHeight);
      await emitParagraphs(page, 3);
      await expect.poll(() => scroller.evaluate((el) => el.scrollHeight)).toBeGreaterThan(heightBefore + 200);
      await expect.poll(() => distanceToBottom(scroller)).toBeLessThanOrEqual(2);
      await expect(page.getByRole("button", { name: /回到底部/ })).toBeHidden();

      await finishMockRun(page, "run-scroll", "completed");
    });

    test("T-043 不在底部时居中悬浮回底按钮，静止单箭头、运行中切双箭头并可一键恢复贴底", async ({
      page,
    }, testInfo) => {
      const now = Date.now();
      await installTauriMock(page, {
        platform: "windows",
        apiKeyConfigured: true,
        initialSessions: [
          {
            id: "sess-long",
            title: "长对话",
            model: "claude-sonnet-4-5",
            createdAtMs: now - 10_000,
            updatedAtMs: now,
            isActive: false,
          },
        ],
        initialMessages: { "sess-long": longHistory(12) },
        sendPlans: [
          {
            kind: "stream",
            sessionId: "sess-long",
            runId: "run-scroll",
            chunks: [{ delayMs: 10, delta: "开始流式回答。" }],
            holdOpen: true,
          },
        ],
      });
      await page.setViewportSize({ width: 1200, height: 800 });
      await page.goto("/");
      await page.getByRole("button", { name: /长对话/ }).first().click();

      const transcript = page.getByLabel("对话记录");
      await expect(transcript.getByText("第 12 轮回答。")).toBeVisible();
      const scroller = chatScroller(page);
      const scrollBtn = page.getByRole("button", { name: /回到底部/ });

      // 初始落底不显示按钮。
      await expect.poll(() => distanceToBottom(scroller)).toBeLessThanOrEqual(2);
      await expect(scrollBtn).toBeHidden();

      // 静止态上翻：显示单向下箭头，居中悬浮于输入舱正上方。
      await scroller.hover();
      await page.mouse.wheel(0, -800);
      await expect.poll(() => distanceToBottom(scroller)).toBeGreaterThan(300);
      await waitForScrollIdle(scroller);

      const idleBtn = page.getByRole("button", { name: "回到底部", exact: true });
      await expect(idleBtn).toBeVisible();
      await expect(idleBtn.locator("svg.lucide-arrow-down")).toBeVisible();
      await expect(idleBtn.locator("svg.lucide-chevrons-down")).toHaveCount(0);
      await expect(idleBtn.locator(".animate-breathe")).toHaveCount(0);

      const geometry = await page.evaluate(() => {
        const scrollerEl = document.querySelector("main")?.parentElement;
        const btn = document.querySelector('button[aria-label="回到底部"]');
        const form = document.querySelector("main form");
        if (!scrollerEl || !btn || !form) throw new Error("缺少滚动容器、回底按钮或输入舱");
        const s = scrollerEl.getBoundingClientRect();
        const b = btn.getBoundingClientRect();
        const f = form.getBoundingClientRect();
        // 按钮左侧水平带不拦截指针，命中应穿透至对话区或滚动容器而非按钮外层。
        const sideHit = document.elementFromPoint(f.left + 24, b.top + b.height / 2);
        const wrapper = btn.parentElement?.parentElement ?? null;
        return {
          width: b.width,
          height: b.height,
          centerDiff: Math.abs(b.left + b.width / 2 - (f.left + f.width / 2)),
          gap: f.top - b.bottom,
          gapBelowComposer: s.bottom - f.bottom,
          sideHitsWrapper: wrapper !== null && sideHit !== null && wrapper.contains(sideHit),
        };
      });
      expect(geometry.width).toBeCloseTo(32, 0);
      expect(geometry.height).toBeCloseTo(32, 0);
      expect(geometry.centerDiff).toBeLessThanOrEqual(2);
      expect(geometry.gap).toBeGreaterThanOrEqual(8);
      expect(geometry.gap).toBeLessThanOrEqual(16);
      expect(geometry.gapBelowComposer).toBeLessThanOrEqual(20);
      expect(geometry.sideHitsWrapper).toBe(false);

      // 打开模型选择弹层时（z-20），弹层压盖在回底按钮之上，按钮中心点击命中弹层而非回底按钮。
      await page.getByRole("button", { name: /模型配置/ }).click();
      await expect(page.getByRole("dialog", { name: "切换模型" })).toBeVisible();
      const overlayCheck = await page.evaluate(() => {
        const btn = document.querySelector('button[aria-label="回到底部"]');
        const dialog = document.querySelector('[role="dialog"]');
        if (!btn || !dialog) throw new Error("缺少回底按钮或模型弹层");
        const b = btn.getBoundingClientRect();
        const d = dialog.getBoundingClientRect();
        const cx = b.left + b.width / 2;
        const cy = b.top + b.height / 2;
        const hit = document.elementFromPoint(cx, cy);
        return {
          overlaps: cx >= d.left && cx <= d.right && cy >= d.top && cy <= d.bottom,
          hitInsideDialog: hit !== null && dialog.contains(hit),
        };
      });
      expect(overlayCheck.overlaps).toBe(true);
      expect(overlayCheck.hitInsideDialog).toBe(true);
      await page.keyboard.press("Escape");
      await expect(page.getByRole("dialog", { name: "切换模型" })).toBeHidden();

      await page.mouse.move(10, 10);
      await saveAcceptanceScreenshot(page, testInfo, `t043-scroll-btn-idle-${scheme}.png`);

      // 点击静止态按钮直接落底并隐藏。
      await idleBtn.click();
      await expect.poll(() => distanceToBottom(scroller)).toBeLessThanOrEqual(2);
      await expect(scrollBtn).toBeHidden();

      // 新建空白会话也不显示按钮；再切回长对话开始流式运行。
      await page.getByRole("button", { name: "新建会话" }).click();
      await expect(scrollBtn).toBeHidden();
      await page.getByRole("button", { name: /长对话/ }).first().click();
      await expect.poll(() => distanceToBottom(scroller)).toBeLessThanOrEqual(2);

      const composer = page.getByLabel("输入消息");
      await composer.fill("继续流式输出");
      await composer.press("Enter");
      await expect(transcript.getByText("开始流式回答。")).toBeVisible();
      await emitParagraphs(page, 4);
      await expect.poll(() => distanceToBottom(scroller)).toBeLessThanOrEqual(2);
      await expect(scrollBtn).toBeHidden();

      // 运行中上翻：切换为带呼吸动效的双向下箭头。
      await scroller.hover();
      await page.mouse.wheel(0, -700);
      await expect.poll(() => distanceToBottom(scroller)).toBeGreaterThan(300);
      await waitForScrollIdle(scroller);

      const runningBtn = page.getByRole("button", { name: "回到底部（正在生成）", exact: true });
      await expect(runningBtn).toBeVisible();
      const runningSvg = runningBtn.locator("svg.lucide-chevrons-down.animate-breathe");
      await expect(runningSvg).toBeVisible();
      await expect(runningBtn.locator("svg.lucide-arrow-down")).toHaveCount(0);

      // 常规模式下呼吸动画生效；开启 prefers-reduced-motion: reduce 时停掉动画但保留双下箭头。
      expect(await runningSvg.evaluate((el) => getComputedStyle(el).animationName)).toBe("breathe");
      await page.emulateMedia({ reducedMotion: "reduce" });
      await expect(runningSvg).toBeVisible();
      expect(await runningSvg.evaluate((el) => getComputedStyle(el).animationName)).toBe("none");
      await page.emulateMedia({ reducedMotion: "no-preference" });

      await page.mouse.move(10, 10);
      await saveAcceptanceScreenshot(page, testInfo, `t043-scroll-btn-running-${scheme}.png`);

      // 点击运行态按钮落底、隐藏并恢复贴底跟随。
      await runningBtn.click();
      await expect.poll(() => distanceToBottom(scroller)).toBeLessThanOrEqual(2);
      await expect(scrollBtn).toBeHidden();
      await emitParagraphs(page, 3);
      await expect.poll(() => distanceToBottom(scroller)).toBeLessThanOrEqual(2);
      await expect(scrollBtn).toBeHidden();

      // 再次上翻后结束运行：按钮保持可见并切回静态单向下箭头。
      await scroller.hover();
      await page.mouse.wheel(0, -700);
      await expect.poll(() => distanceToBottom(scroller)).toBeGreaterThan(300);
      await waitForScrollIdle(scroller);
      await expect(runningBtn).toBeVisible();

      await finishMockRun(page, "run-scroll", "completed");
      await expect(idleBtn).toBeVisible();
      await expect(idleBtn.locator("svg.lucide-arrow-down")).toBeVisible();
      await expect(idleBtn.locator("svg.lucide-chevrons-down")).toHaveCount(0);
      await expect(idleBtn.locator(".animate-breathe")).toHaveCount(0);
    });
    }
    test("T-044 滚动中的正文不从输入舱下方底缝露出半截字", async ({ page }, testInfo) => {
      const now = Date.now();
      await installTauriMock(page, {
        platform: "windows",
        apiKeyConfigured: true,
        initialSessions: [
          {
            id: "sess-long",
            title: "长对话",
            model: "claude-sonnet-4-5",
            createdAtMs: now - 10_000,
            updatedAtMs: now,
            isActive: false,
          },
        ],
        initialMessages: { "sess-long": longHistory(10) },
      });
      await page.goto("/");
      await page.getByRole("button", { name: /长对话/ }).first().click();
      await expect(page.getByLabel("对话记录").getByText("第 10 轮回答。")).toBeVisible();

      const scroller = chatScroller(page);
      await expect.poll(() => distanceToBottom(scroller)).toBeLessThanOrEqual(2);
      const { band: blankBand, height } = await composerBottomBand(page);
      expect(height).toBeGreaterThanOrEqual(10);

      // 上翻到中途：正文正在输入舱下方经过。
      await scroller.hover();
      await page.mouse.wheel(0, -600);
      await expect.poll(() => distanceToBottom(scroller)).toBeGreaterThan(300);
      await waitForScrollIdle(scroller);
      await afterTwoFrames(page);

      const { band: scrolledBand } = await composerBottomBand(page);
      await saveAcceptanceScreenshot(page, testInfo, `t044-composer-band-${scheme}.png`);
      expect(scrolledBand.equals(blankBand)).toBe(true);

      // 像素带只证明底缝不露字，遮挡形状另用几何量钉住：整宽覆盖、底部实色向上渐隐、渐隐区伸到输入舱上方。
      const measureVeil = () =>
        page.evaluate(() => {
          const main = document.querySelector("main") as HTMLElement | null;
          const scrollerEl = main?.parentElement as HTMLElement | null;
          const form = main?.querySelector("form") as HTMLElement | null;
          const fade = document.querySelector("[data-composer-fade]") as HTMLElement | null;
          if (!scrollerEl || !form || !fade) throw new Error("缺少滚动容器、输入舱或遮挡层");
          const formRect = form.getBoundingClientRect();
          const fadeRect = fade.getBoundingClientRect();
          const scrollerRect = scrollerEl.getBoundingClientRect();
          return {
            backgroundImage: getComputedStyle(fade).backgroundImage,
            veilWidth: fadeRect.width,
            scrollerWidth: scrollerEl.clientWidth,
            fadeAboveComposer: formRect.top - fadeRect.top,
            formHeight: formRect.height,
            veilBottomGap: Math.abs(fadeRect.bottom - scrollerRect.bottom),
          };
        });

      const veil = await measureVeil();
      expect(veil.backgroundImage).toContain("linear-gradient");
      expect(Math.abs(veil.veilWidth - veil.scrollerWidth)).toBeLessThanOrEqual(1);
      expect(veil.fadeAboveComposer).toBeGreaterThanOrEqual(16);

      // 多行草稿撑高输入舱（至 min(140px, 22vh) 上限）时，遮挡仍贴底覆盖整条底缝与两侧。
      const composer = page.getByLabel("输入消息");
      await composer.fill(Array.from({ length: 12 }, (_, i) => `第 ${i + 1} 行撑高草稿`).join("\n"));
      await composer.blur();
      await afterTwoFrames(page);
      expect(await distanceToBottom(scroller)).toBeGreaterThan(100);

      const tallVeil = await measureVeil();
      expect(tallVeil.formHeight).toBeGreaterThan(veil.formHeight + 40);
      expect(Math.abs(tallVeil.veilWidth - tallVeil.scrollerWidth)).toBeLessThanOrEqual(1);
      expect(tallVeil.fadeAboveComposer).toBeGreaterThanOrEqual(16);
      expect(tallVeil.veilBottomGap).toBeLessThanOrEqual(1);

      const { band: tallScrolledBand } = await composerBottomBand(page);
      expect(tallScrolledBand.equals(blankBand)).toBe(true);
    });
  });
}
