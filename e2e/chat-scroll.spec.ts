import { expect, test } from "@playwright/test";
import type { Locator, Page } from "@playwright/test";

import type { ChatMessageDto } from "../src/types/chat";
import { emitMockEvent, finishMockRun, installTauriMock } from "./tauri-mock";

// T-042 主画布贴底跟随与 macOS 风格细滚动条：jsdom 不做布局，这里在真实 Chromium 里核对几何量。
const PARAGRAPH = "这是一段用于撑高对话流的历史回复，包含足够多的文字以便在默认窗口中折行显示。".repeat(3);

function longHistory(turns: number): ChatMessageDto[] {
  const messages: ChatMessageDto[] = [];
  for (let i = 0; i < turns; i += 1) {
    messages.push({ id: `m-u${i}`, role: "user", content: `第 ${i + 1} 个问题` });
    messages.push({
      id: `m-a${i}`,
      role: "assistant",
      content: `第 ${i + 1} 轮回答。\n\n${PARAGRAPH}\n\n${PARAGRAPH}`,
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
    { id: "m-uc", role: "user", content: "分步骤检查项目" },
    {
      id: "m-ac",
      role: "assistant",
      content: "检查完成。",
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

for (const scheme of ["light", "dark"] as const) {
  test.describe(`对话贴底跟随与细滚动条（${scheme}）`, () => {
    test.use({ colorScheme: scheme });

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

      // 无头 Chromium 默认隐藏滚动条（--hide-scrollbars），轨道宽度无法在此测量，
      // 滚动条规则由 src/test/design-tokens.test.ts 的 T-042 结构测试锁住。

      // 先上翻再发送：发送强制回到底部并恢复跟随。
      await scroller.hover();
      await page.mouse.wheel(0, -800);
      await expect.poll(() => distanceToBottom(scroller)).toBeGreaterThan(300);

      const composer = page.getByLabel("输入消息");
      await composer.fill("继续展开说明");
      await composer.press("Enter");
      await expect(transcript.getByText("开始回答。")).toBeVisible();
      await expect.poll(() => distanceToBottom(scroller)).toBeLessThanOrEqual(2);

      await emitParagraphs(page, 4);
      await expect.poll(() => distanceToBottom(scroller)).toBeLessThanOrEqual(2);

      await page.mouse.move(400, 300);
      await scroller.hover();
      await page.screenshot({ path: testInfo.outputPath(`t042-follow-hover-${scheme}.png`) });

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
      // 滚到底时输入舱贴住视口底部（sticky bottom-4 留 16px），下方没有空白滚动区。
      const gapBelowComposer = await scroller.evaluate((el) => {
        const form = el.querySelector("form");
        if (!form) throw new Error("缺少输入舱");
        return el.getBoundingClientRect().bottom - form.getBoundingClientRect().bottom;
      });
      expect(gapBelowComposer).toBeLessThanOrEqual(20);
      await page.screenshot({ path: testInfo.outputPath(`t042-collapsed-steps-bottom-${scheme}.png`) });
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

      await liveOutput.hover();
      await page.mouse.wheel(0, -150);
      await page.mouse.wheel(0, -150);
      await expect.poll(() => liveOutput.evaluate((el) => el.scrollTop)).toBeLessThan(innerBefore - 100);
      expect(await distanceToBottom(scroller)).toBeLessThanOrEqual(2);

      const heightBefore = await scroller.evaluate((el) => el.scrollHeight);
      await emitParagraphs(page, 3);
      await expect.poll(() => scroller.evaluate((el) => el.scrollHeight)).toBeGreaterThan(heightBefore + 200);
      await expect.poll(() => distanceToBottom(scroller)).toBeLessThanOrEqual(2);

      await finishMockRun(page, "run-scroll", "completed");
    });
  });
}
