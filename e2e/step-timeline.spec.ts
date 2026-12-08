import { expect, test } from "@playwright/test";
import type { Page } from "@playwright/test";

import type { ChatMessageDto } from "../src/types/ipc-chat";
import { assertChatLayoutInvariants } from "./layout-invariants";
import { emitMockEvent, finishMockRun, installTauriMock } from "./tauri-mock";
import { DUAL_SCHEMES, saveAcceptanceScreenshot, shouldRunFunctionalScheme } from "./screenshot";

// T-019/T-036 历史步骤与实时按步聚合时间轴的端到端路径；亮/暗两种外观各跑一遍并留存截图供视觉核验。
const HISTORY: ChatMessageDto[] = [
  { id: "m-u1", role: "user", content: "读取配置并总结" },
  {
    id: "m-a1",
    role: "assistant",
    content: "先读取 README 并检查当前环境变量。\n\n配置正常，入口在 README。",
    status: "completed",
    usage: { inputTokens: 1100, outputTokens: 300 },
    steps: [
      {
        id: "run-g:step:0",
        stepIndex: 0,
        model: "claude-sonnet-4-5",
        durationMs: 1500,
        firstTokenMs: 420,
        modelDurationMs: 1420,
        stopReason: { kind: "tool_use" },
        usage: {
          inputTokens: 900,
          outputTokens: 200,
          cacheReadTokens: 420,
          cacheCreationTokens: 80,
          reasoningTokens: 60,
        },
        thinkingText: "先读 README，再执行环境检查",
        hasRedactedThinking: true,
        text: "先读取 README 并检查当前环境变量。",
        toolCalls: [
          {
            toolUseId: "tu-1",
            toolName: "read_file",
            arguments: { path: "README.md" },
            output: { content: [{ type: "text", text: "# zach-agent" }], isError: false },
            durationMs: 12,
            status: "completed",
          },
          {
            toolUseId: "tu-2",
            toolName: "run_cmd",
            arguments: { cmd: "env", api_key: "[REDACTED]" },
            output: { content: [{ type: "text", text: "TOKEN=[REDACTED]" }], isError: true },
            durationMs: 30,
            status: "error",
          },
        ],
        status: "completed",
      },
      {
        id: "run-g:step:1",
        stepIndex: 1,
        model: "claude-sonnet-4-5",
        durationMs: 1700,
        firstTokenMs: 300,
        modelDurationMs: 1300,
        stopReason: { kind: "end_turn" },
        usage: { inputTokens: 200, outputTokens: 100 },
        hasRedactedThinking: true,
        text: "配置正常，入口在 README。",
        toolCalls: [],
        status: "completed",
      },
    ],
  },
  { id: "m-u2", role: "user", content: "再试一次" },
  {
    id: "run-h:step:0",
    role: "assistant",
    content: "",
    status: "failed",
    steps: [
      {
        id: "run-h:step:0",
        stepIndex: 0,
        model: "claude-sonnet-4-5",
        durationMs: 50,
        toolCalls: [],
        error: "上游拒绝 [REDACTED]",
        status: "failed",
      },
    ],
  },
];

// 展开/旋转过渡为 180ms，截图前等 CSS 过渡结束，避免拍到半展开状态；呼吸点是无限动画，不能等。
// 被取消的过渡也算落定：T-042 贴底跟随会把步头按钮滚到静止指针下又滚走，悬停变色过渡中途取消，
// 其 finished 以 AbortError 拒绝，不应让截图前的等待失败。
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

// T-032 内置工具语义化展示：file_edit 入参差异与 terminal_exec 非 0 退出码，出参格式取自 crates/tool-fs 与 tool-terminal。
const BUILTIN_HISTORY: ChatMessageDto[] = [
  { id: "m-u1", role: "user", content: "修复失败的测试" },
  {
    id: "m-a1",
    role: "assistant",
    content: "先修改 total 求和逻辑再跑测试。\n\n已修改 src/lib.rs，测试仍有 1 个失败。",
    status: "completed",
    usage: { inputTokens: 800, outputTokens: 200 },
    steps: [
      {
        id: "run-b:step:0",
        stepIndex: 0,
        model: "claude-sonnet-4-5",
        durationMs: 2400,
        stopReason: { kind: "tool_use" },
        usage: { inputTokens: 600, outputTokens: 140 },
        text: "先修改 total 求和逻辑再跑测试。",
        toolCalls: [
          {
            toolUseId: "tu-edit",
            toolName: "file_edit",
            arguments: {
              path: "src/lib.rs",
              old_string: "fn total(items: &[u32]) -> u32 {\n    items.iter().count() as u32\n}",
              new_string: "fn total(items: &[u32]) -> u32 {\n    items.iter().sum()\n}",
            },
            output: { content: [{ type: "text", text: "已在 src/lib.rs 中替换 1 处匹配（共 58 字节）" }], isError: false },
            durationMs: 4,
            status: "completed",
          },
          {
            toolUseId: "tu-test",
            toolName: "terminal_exec",
            arguments: { command: "cargo test", cwd: "crates/core" },
            output: {
              content: [
                {
                  type: "text",
                  text: "exit_code: 101\nstdout:\nrunning 3 tests\ntest total_sums ... FAILED\nstderr:\nerror: test failed, to rerun pass `--lib`\n",
                },
              ],
              isError: true,
            },
            durationMs: 2100,
            status: "error",
          },
        ],
        status: "completed",
      },
      {
        id: "run-b:step:1",
        stepIndex: 1,
        model: "claude-sonnet-4-5",
        durationMs: 300,
        stopReason: { kind: "end_turn" },
        usage: { inputTokens: 200, outputTokens: 60 },
        text: "已修改 src/lib.rs，测试仍有 1 个失败。",
        toolCalls: [],
        status: "completed",
      },
    ],
  },
];

for (const scheme of DUAL_SCHEMES) {
  test.describe(`步骤时间轴（${scheme}）`, () => {
    test.use({ colorScheme: scheme });

    test("历史步骤：完成态胶囊、1px 导轨、多工具与报错子行、[REDACTED] 等宽块", async ({ page }, testInfo) => {
      const pageErrors: string[] = [];
      page.on("pageerror", (error) => pageErrors.push(error.message));
      const now = Date.now();
      await installTauriMock(page, {
        platform: "windows",
        apiKeyConfigured: true,
        initialSessions: [
          {
            id: "sess-steps",
            title: "读取配置并总结",
            model: "claude-sonnet-4-5",
            createdAtMs: now - 5_000,
            updatedAtMs: now,
            isActive: false,
          },
        ],
        initialMessages: { "sess-steps": HISTORY },
      });
      await page.goto("/");

      const transcript = page.getByLabel("对话记录");
      await expect(transcript.getByText("配置正常，入口在 README。")).toHaveCount(1);
      await expect(transcript.getByText("配置正常，入口在 README。")).toBeVisible();
      const capsule = transcript.getByRole("button", {
        name: /^已完成 2 步 3\.2s 150 tok\/s ↑\s*1\.1k ↓\s*300 缓存 47%$/,
      });
      await expect(capsule).toBeVisible();
      await expect(capsule).toHaveAttribute("aria-expanded", "false");
      await expect(capsule.locator('[data-rate-scope="turn"]')).toHaveAttribute(
        "title",
        "本轮平均速率 150.0 tok/s：下行 300 / 纯生成 2.0s（统计 2 步）",
      );
      await expect(capsule.locator('[data-cache-scope="turn"]')).toHaveAttribute(
        "title",
        "本轮缓存命中 47%：缓存读 420 / 上行 900 · 缓存写 80（统计 1 步）",
      );
      const capsuleBox = await capsule.boundingBox();
      expect(capsuleBox?.height).toBe(32);
      // T-036：第 2 回合（failed 异常终态）默认直接展开显示报错原因。
      const failedCapsule = transcript.getByRole("button", { name: /未完成 1 步/ });
      await expect(failedCapsule).toHaveAttribute("aria-expanded", "true");
      await expect(transcript.getByText("执行失败")).toBeVisible();
      await expect(transcript.getByText("上游拒绝 [REDACTED]")).toBeVisible();
      await settle(page);
      await assertChatLayoutInvariants(page);
      await saveAcceptanceScreenshot(page, testInfo, `t019-capsule-${scheme}.png`);

      await capsule.click();
      const list = transcript.getByRole("list", { name: "执行步骤" }).first();
      await expect(list).toBeVisible();
      const rail = await list.evaluate((el) => {
        const style = window.getComputedStyle(el);
        return {
          borderLeft: style.borderLeftWidth,
          borderTop: style.borderTopWidth,
          shadow: style.boxShadow,
        };
      });
      expect(rail).toEqual({ borderLeft: "1px", borderTop: "0px", shadow: "none" });
      await expect(list.locator("[data-timeline-step]")).toHaveCount(2);

      // T-052：多步完成态点开外层后全部步骤默认展开（免逐个点开）；检查双行步头模型名、首字/速率/上下行微分组、中间正文、工具与加密推理，且末步不重复渲染正文。
      const step1Btn = list.getByRole("button", {
        name: /^第 1 步 claude-sonnet-4-5 1\.5s 首字 420ms 200 tok\/s ↑\s*900 ↓\s*200 缓存 47%$/,
      });
      const step2Btn = list.getByRole("button", {
        name: /^第 2 步 claude-sonnet-4-5 1\.7s 首字 300ms 100 tok\/s ↑\s*200 ↓\s*100$/,
      });
      await expect(step1Btn).toHaveAttribute("aria-expanded", "true");
      await expect(step2Btn).toHaveAttribute("aria-expanded", "true");
      // T-055：第 1 步上报缓存读（420/900）显示命中率，第 2 步未上报不显示；标题栏会话命中率只计上报步骤。
      await expect(step1Btn.locator('[data-metric-group="cache"]')).toHaveAttribute(
        "title",
        "缓存命中 47%：缓存读 420 / 上行 900 · 缓存写 80",
      );
      await expect(step2Btn.locator('[data-metric-group="cache"]')).toHaveCount(0);
      const sessionCache = page.getByRole("banner").locator("[data-session-cache]");
      await expect(sessionCache).toHaveText("缓存命中 47%");
      await expect(sessionCache).toHaveAttribute(
        "title",
        "本会话缓存命中 47%：缓存读 420 / 上行 900 · 缓存写 80（统计 1 步）",
      );
      await expect(list.locator("[data-timeline-row]")).toHaveCount(4);
      await expect(list.getByText("先读取 README 并检查当前环境变量。")).toBeVisible();
      await expect(transcript.getByText("配置正常，入口在 README。")).toHaveCount(1);

      await list.getByRole("button", { name: /run_cmd env/ }).click();
      const io = page.getByRole("region", { name: "run_cmd env 的详情" });
      await expect(io).toBeVisible();
      await expect(io).toContainText('"api_key": "[REDACTED]"');
      await expect(io).toContainText("TOKEN=[REDACTED]");
      expect(await io.evaluate((el) => window.getComputedStyle(el).fontFamily)).toMatch(/mono|Consolas|Menlo/i);

      await list.getByRole("button", { name: /推理 先读 README/ }).click();
      const reasoningDetail = page.getByRole("region", { name: "推理与 Token 详情" }).first();
      await expect(reasoningDetail).toContainText("部分推理内容已由模型加密，无法查看");
      await expect(reasoningDetail.locator('dl[data-usage-section="identity"]')).toContainText(
        "claude-sonnet-4-5",
      );
      await expect(reasoningDetail.locator('dl[data-usage-section="timing"]')).toContainText("420ms");
      await expect(reasoningDetail.locator('dl[data-usage-section="timing"]')).toContainText("1.4s");
      await expect(reasoningDetail.locator('dl[data-usage-section="timing"]')).toContainText("1.5s");
      await expect(reasoningDetail.locator('dl[data-usage-section="timing"]')).toContainText("200.0 tok/s");
      await expect(reasoningDetail.locator('dl[data-usage-section="tokens"]')).toContainText("900");
      await expect(reasoningDetail.locator('dl[data-usage-section="tokens"]')).toContainText("200");
      await expect(reasoningDetail.locator('dl[data-usage-section="tokens"]')).toContainText("420");
      await expect(reasoningDetail.locator('dl[data-usage-section="tokens"]')).toContainText("80");
      await expect(reasoningDetail.locator('dl[data-usage-section="tokens"]')).toContainText("60");
      await expect(reasoningDetail.locator('dl[data-usage-section="tokens"]')).toContainText("缓存命中47%");

      await settle(page);
      await saveAcceptanceScreenshot(page, testInfo, `t019-timeline-${scheme}.png`, { fullPage: true });

      const html = await page.content();
      expect(html).not.toMatch(/opaque|signature|sk-ant-|ghp_/);
      expect(pageErrors).toEqual([]);
    });

    if (shouldRunFunctionalScheme(scheme)) {
    test("实时工具步骤：运行态呼吸点胶囊，停止后统一收口为中止状态", async ({ page }, testInfo) => {
      await installTauriMock(page, {
        platform: "windows",
        apiKeyConfigured: true,
        sendPlans: [
          {
            kind: "stream",
            sessionId: "sess-live",
            runId: "run-live",
            chunks: [{ delayMs: 10, thinking: "规划检索" }],
            holdOpen: true,
          },
        ],
      });
      await page.goto("/");

      const composer = page.getByLabel("输入消息");
      await composer.fill("搜索 unwrap 并统计");
      await composer.press("Enter");
      const transcript = page.getByLabel("对话记录");
      await expect(transcript.getByRole("status")).toContainText("正在思考");

      await emitMockEvent(page, "run-live", {
        sessionId: "sess-live",
        runId: "run-live",
        seq: 50,
        type: "redacted_thinking",
        stepIndex: 0,
        blockIndex: 1,
      });
      await emitMockEvent(page, "run-live", {
        sessionId: "sess-live",
        runId: "run-live",
        seq: 51,
        type: "tool_call_started",
        stepIndex: 0,
        toolUseId: "tu-grep",
        toolName: "grep",
        arguments: { pattern: "unwrap", token: "[REDACTED]" },
      });
      const status = transcript.getByRole("status");
      await expect(status).toContainText("正在执行 grep unwrap");
      await expect(status.locator("[data-summary-duration]")).toHaveText(/^\d+\.\ds$/);
      const capsule = transcript.getByRole("button", { name: /正在执行 grep unwrap/ });
      // T-036：流式期间外层与当前步默认展开，无需点击胶囊即可实时看到工具行。
      await expect(capsule).toHaveAttribute("aria-expanded", "true");
      await expect(capsule.locator(".animate-breathe")).toHaveCount(1);
      await settle(page);
      await saveAcceptanceScreenshot(page, testInfo, `t019-running-${scheme}.png`);

      await page.getByRole("button", { name: "停止生成" }).click();
      await expect(transcript.getByText("已停止生成")).toBeVisible();
      await expect(transcript.getByRole("button", { name: /^已停止 1 步/ })).toHaveAttribute(
        "aria-expanded",
        "true",
      );
      await expect(transcript.locator(".animate-breathe")).toHaveCount(0);
      const toolRow = transcript.getByRole("button", { name: /^grep unwrap/ });
      // 用户主动停止不是故障：被打断的工具行与“已中止”说明保持中性灰，时间轴内不出现 text-danger。
      await expect(toolRow.locator(".lucide-wrench")).toHaveClass(/text-fg-secondary/);
      await expect(toolRow.locator(".lucide-wrench")).not.toHaveClass(/text-danger/);
      // 出参等宽块（收折中）用 pre 渲染，这里只取行下方的说明文字。
      await expect(transcript.locator("p", { hasText: "已中止" })).toBeVisible();
      await expect(transcript.locator("[data-step-timeline] .text-danger")).toHaveCount(0);
      await settle(page);
      await saveAcceptanceScreenshot(page, testInfo, `t019-cancelled-${scheme}.png`);

      // T-026：被打断的工具收口为 cancelled，未收到出参，展开区以“已中止”占位而非“无输出”。
      await toolRow.click();
      const io = page.getByRole("region", { name: "grep unwrap 的详情" });
      await expect(io).toBeVisible();
      await expect(io).toContainText("已中止");
      await expect(io).not.toContainText("无输出");
      await expect(transcript.locator("[data-step-timeline] .text-danger")).toHaveCount(0);
      await settle(page);
      await saveAcceptanceScreenshot(page, testInfo, `t026-running-stop-${scheme}.png`);
    });

    test("工具报错结束后停止：报错工具行保持 danger，另补中性“已中止”行", async ({ page }, testInfo) => {
      const pageErrors: string[] = [];
      page.on("pageerror", (error) => pageErrors.push(error.message));
      await installTauriMock(page, {
        platform: "windows",
        apiKeyConfigured: true,
        sendPlans: [
          {
            kind: "stream",
            sessionId: "sess-err-stop",
            runId: "run-err-stop",
            chunks: [{ delayMs: 10, thinking: "先构建" }],
            holdOpen: true,
          },
        ],
      });
      await page.goto("/");

      const composer = page.getByLabel("输入消息");
      await composer.fill("构建项目");
      await composer.press("Enter");
      const transcript = page.getByLabel("对话记录");
      await expect(transcript.getByRole("status")).toContainText("正在思考");

      await emitMockEvent(page, "run-err-stop", {
        sessionId: "sess-err-stop",
        runId: "run-err-stop",
        seq: 50,
        type: "tool_call_started",
        stepIndex: 0,
        toolUseId: "tu-build",
        toolName: "run_cmd",
        arguments: { cmd: "cargo build" },
      });
      await emitMockEvent(page, "run-err-stop", {
        sessionId: "sess-err-stop",
        runId: "run-err-stop",
        seq: 51,
        type: "tool_call_finished",
        stepIndex: 0,
        toolUseId: "tu-build",
        toolName: "run_cmd",
        output: { content: [{ type: "text", text: "退出码 101\n编译失败" }], isError: true },
        durationMs: 420,
      });
      await expect(transcript.getByRole("status")).not.toContainText("正在执行 run_cmd");

      await page.getByRole("button", { name: "停止生成" }).click();
      await expect(transcript.getByText("已停止生成")).toBeVisible();
      const capsule = transcript.getByRole("button", { name: /^已停止 1 步/ });
      await expect(capsule).toHaveAttribute("aria-expanded", "true");
      const list = transcript.getByRole("list", { name: "执行步骤" });
      await expect(list).toBeVisible();
      // 推理行 + 报错工具行 + 中性中止行。
      const rows = list.locator("[data-timeline-row]");
      await expect(rows).toHaveCount(3);
      const toolItem = list.locator('[data-timeline-row="tool"]');
      await expect(toolItem.locator(".lucide-wrench")).toHaveClass(/text-danger/);
      await expect(toolItem.locator("p", { hasText: "退出码 101" })).toHaveClass(/text-danger/);
      const abortedItem = list.locator('[data-timeline-row="abnormal"]');
      await expect(abortedItem).toContainText("已中止");
      await expect(abortedItem.locator(".text-danger")).toHaveCount(0);
      await expect(abortedItem.locator(".lucide-circle-slash")).toHaveClass(/text-fg-secondary/);
      await settle(page);
      await saveAcceptanceScreenshot(page, testInfo, `t026-error-stop-${scheme}.png`);
      expect(pageErrors).toEqual([]);
    });
    }

    test("内置工具：file_edit 灰阶差异与 terminal_exec 非 0 退出码", async ({ page }, testInfo) => {
      const pageErrors: string[] = [];
      page.on("pageerror", (error) => pageErrors.push(error.message));
      const now = Date.now();
      await installTauriMock(page, {
        platform: "windows",
        apiKeyConfigured: true,
        initialSessions: [
          {
            id: "sess-builtin",
            title: "修复失败的测试",
            model: "claude-sonnet-4-5",
            createdAtMs: now - 5_000,
            updatedAtMs: now,
            isActive: false,
          },
        ],
        initialMessages: { "sess-builtin": BUILTIN_HISTORY },
      });
      await page.goto("/");

      const transcript = page.getByLabel("对话记录");
      await transcript.getByRole("button", { name: /^已完成 2 步/ }).click();
      const list = transcript.getByRole("list", { name: "执行步骤" });
      await expect(list).toBeVisible();
      // T-052：终态点开外层即全步展开，第 1 步内工具行立即可见。
      await expect(list.getByRole("button", { name: /^第 1 步/ })).toHaveAttribute("aria-expanded", "true");

      const editRow = list.getByRole("button", { name: /^编辑 src\/lib\.rs/ });
      await expect(editRow.locator(".lucide-file-pen")).toHaveClass(/text-fg-secondary/);
      await editRow.click();
      const editDetail = page.getByRole("region", { name: "编辑 src/lib.rs 的详情" });
      await expect(editDetail).toBeVisible();
      await expect(editDetail).toContainText("file_edit");
      const diffLines = editDetail.locator("[data-diff-line]");
      await expect(diffLines).toHaveText([
        "  fn total(items: &[u32]) -> u32 {",
        "-     items.iter().count() as u32",
        "+     items.iter().sum()",
        "  }",
      ]);
      await expect(editDetail).toContainText("已在 src/lib.rs 中替换 1 处匹配");
      // 展开区不加卡片外框，差异行不刷彩色底（anti-patterns 第 2 节）。
      const frame = await editDetail.evaluate((el) => {
        const style = window.getComputedStyle(el);
        return { border: style.borderTopWidth, shadow: style.boxShadow };
      });
      expect(frame).toEqual({ border: "0px", shadow: "none" });
      const lineBackgrounds = await diffLines.evaluateAll((els) =>
        els.map((el) => ({
          kind: (el as HTMLElement).dataset.diffLine,
          bg: window.getComputedStyle(el).backgroundColor,
        })),
      );
      for (const item of lineBackgrounds) {
        if (item.kind === "same") {
          expect(item.bg).toBe("rgba(0, 0, 0, 0)");
        } else if (item.kind === "del") {
          expect(item.bg).toBe(
            scheme === "light" ? "rgba(196, 18, 31, 0.08)" : "rgba(255, 105, 97, 0.14)",
          );
        } else if (item.kind === "add") {
          expect(item.bg).toBe(
            scheme === "light" ? "rgba(19, 111, 50, 0.09)" : "rgba(74, 222, 128, 0.12)",
          );
        }
      }
      await settle(page);
      await saveAcceptanceScreenshot(page, testInfo, `t032-edit-diff-${scheme}.png`, { fullPage: true });

      await editRow.click();
      const execItem = list.locator('[data-timeline-row="tool"]', { hasText: "运行 cargo test" });
      const execRow = execItem.getByRole("button");
      await expect(execRow).toHaveAccessibleName(/^运行 cargo test · crates\/core/);
      await expect(execRow.locator(".lucide-terminal")).toHaveClass(/text-danger/);
      await expect(execItem.locator(":scope > p")).toHaveText("退出码 101");
      await expect(execItem.locator(":scope > p")).toHaveClass(/text-danger/);
      await execRow.click();
      const execDetail = page.getByRole("region", { name: "运行 cargo test · crates/core 的详情" });
      await expect(execDetail).toBeVisible();
      await expect(execDetail.locator("pre", { hasText: "$ cargo test" })).toBeVisible();
      await expect(execDetail.getByText("退出码 101", { exact: true })).toHaveClass(/text-danger/);
      await expect(execDetail.getByText("stdout", { exact: true })).toBeVisible();
      await expect(execDetail.getByText("stderr", { exact: true })).toBeVisible();
      await expect(execDetail).toContainText("error: test failed, to rerun pass `--lib`");
      await settle(page);
      await saveAcceptanceScreenshot(page, testInfo, `t032-terminal-error-${scheme}.png`, { fullPage: true });
      expect(pageErrors).toEqual([]);
    });

    if (shouldRunFunctionalScheme(scheme)) {
    test("终端实时输出：按 200 ms 间隔下发 3 个增量，首个增量早于 tool_call_finished 可见，结束后切换最终视图", async ({
      page,
    }) => {
      const pageErrors: string[] = [];
      page.on("pageerror", (error) => pageErrors.push(error.message));
      await installTauriMock(page, {
        platform: "windows",
        apiKeyConfigured: true,
        sendPlans: [
          {
            kind: "stream",
            sessionId: "sess-stream-ok",
            runId: "run-stream-ok",
            chunks: [
              {
                delayMs: 10,
                event: {
                  type: "tool_call_started",
                  stepIndex: 0,
                  toolUseId: "tu-stream-ok",
                  toolName: "terminal_exec",
                  arguments: { command: "cargo test -p agent-core" },
                },
              },
              {
                delayMs: 200,
                event: {
                  type: "tool_output_delta",
                  stepIndex: 0,
                  toolUseId: "tu-stream-ok",
                  channel: "stdout",
                  text: "Compiling agent-core v0.1.0\n",
                },
              },
              {
                delayMs: 200,
                event: {
                  type: "tool_output_delta",
                  stepIndex: 0,
                  toolUseId: "tu-stream-ok",
                  channel: "stdout",
                  text: "running 12 tests\n",
                },
              },
              {
                delayMs: 200,
                event: {
                  type: "tool_output_delta",
                  stepIndex: 0,
                  toolUseId: "tu-stream-ok",
                  channel: "stderr",
                  text: "warning: unused_test_helper\n",
                },
              },
            ],
            holdOpen: true,
          },
        ],
      });
      await page.goto("/");

      const composer = page.getByLabel("输入消息");
      await composer.fill("运行单元测试");
      await composer.press("Enter");

      const transcript = page.getByLabel("对话记录");
      const capsule = transcript.getByRole("button", { name: /正在运行 cargo test -p agent-core/ });
      await expect(capsule).toBeVisible();
      // T-036：流式期间时间轴默认展开，运行中的 terminal_exec 无需点击胶囊即自动展开详情。
      await expect(capsule).toHaveAttribute("aria-expanded", "true");

      const execRow = transcript.getByRole("button", { name: /^运行 cargo test -p agent-core/ });
      await expect(execRow).toHaveAttribute("aria-expanded", "true");
      const execDetail = page.getByRole("region", { name: "运行 cargo test -p agent-core 的详情" });
      await expect(execDetail).toBeVisible();

      // 断言三个按 200ms 间隔下发的增量文本在 tool_call_finished 到达之前就已可见（仍在运行态，尚未出现“退出码 0”）。
      await expect(execDetail.locator("[data-live-output]")).toContainText("Compiling agent-core v0.1.0");
      await expect(execDetail.locator("[data-live-output]")).toContainText("running 12 tests");
      await expect(execDetail.locator("[data-live-output]")).toContainText("warning: unused_test_helper");
      await expect(execDetail).not.toContainText("退出码 0");
      await expect(execRow.locator(".animate-breathe")).toHaveCount(1);

      // 显式推送 tool_call_finished、收尾步与 run_finished，避免高并发 worker 下 350ms 竞态。
      await emitMockEvent(page, "run-stream-ok", {
        sessionId: "sess-stream-ok",
        runId: "run-stream-ok",
        seq: 20,
        type: "tool_call_finished",
        stepIndex: 0,
        toolUseId: "tu-stream-ok",
        toolName: "terminal_exec",
        output: {
          content: [
            {
              type: "text",
              text: "exit_code: 0\nstdout:\ntest result: ok. 12 passed; 0 failed\n",
            },
          ],
          isError: false,
        },
        durationMs: 950,
      });
      await emitMockEvent(page, "run-stream-ok", {
        sessionId: "sess-stream-ok",
        runId: "run-stream-ok",
        seq: 21,
        type: "step_finished",
        stepIndex: 0,
        durationMs: 980,
        usage: { inputTokens: 120, outputTokens: 30 },
        stopReason: { kind: "tool_use" },
        model: "claude-sonnet-4-5",
      });
      await emitMockEvent(page, "run-stream-ok", {
        sessionId: "sess-stream-ok",
        runId: "run-stream-ok",
        seq: 22,
        type: "step_started",
        stepIndex: 1,
      });
      await emitMockEvent(page, "run-stream-ok", {
        sessionId: "sess-stream-ok",
        runId: "run-stream-ok",
        seq: 23,
        type: "text_delta",
        stepIndex: 1,
        blockIndex: 0,
        delta: "全部 12 项测试通过。",
      });
      await emitMockEvent(page, "run-stream-ok", {
        sessionId: "sess-stream-ok",
        runId: "run-stream-ok",
        seq: 24,
        type: "step_finished",
        stepIndex: 1,
        durationMs: 120,
        usage: { inputTokens: 40, outputTokens: 15 },
        stopReason: { kind: "end_turn" },
        model: "claude-sonnet-4-5",
      });
      await finishMockRun(page, "run-stream-ok", "completed");

      // 等待运行结束：外层自动收折并切回终态按步回溯视图，末步纯正文铺底；点开汇总条即全步展开，单条工具详情按需点开并切换 T-032 最终视图。
      const doneCapsule = transcript.getByRole("button", { name: /^已完成 2 步/ });
      await expect(doneCapsule).toHaveAttribute("aria-expanded", "false");
      await expect(transcript.getByText("全部 12 项测试通过。")).toBeVisible();
      await expect(transcript.getByText("全部 12 项测试通过。")).toHaveCount(1);
      await doneCapsule.click();
      await expect(transcript.getByRole("button", { name: /^第 1 步/ })).toHaveAttribute("aria-expanded", "true");
      const finalExecRow = transcript.getByRole("button", { name: /^运行 cargo test -p agent-core/ });
      await expect(finalExecRow).toHaveAttribute("aria-expanded", "false");
      await finalExecRow.click();
      const finalExecDetail = page.getByRole("region", { name: "运行 cargo test -p agent-core 的详情" });
      await expect(finalExecDetail.locator("[data-live-output]")).toHaveCount(0);
      await expect(finalExecDetail).toContainText("退出码 0");
      await expect(finalExecDetail).toContainText("test result: ok. 12 passed; 0 failed");
      expect(pageErrors).toEqual([]);
    });

    test("终端实时输出超 64 KiB 截断提示与中途停止：保留已收到文本且工具行为中性", async ({
      page,
    }, testInfo) => {
      const pageErrors: string[] = [];
      page.on("pageerror", (error) => pageErrors.push(error.message));
      const bulkLines = Array.from(
        { length: 2500 },
        (_, i) => `compiling module-${String(i).padStart(4, "0")} ... ok\n`,
      ).join("");
      await installTauriMock(page, {
        platform: "windows",
        apiKeyConfigured: true,
        sendPlans: [
          {
            kind: "stream",
            sessionId: "sess-stream-stop",
            runId: "run-stream-stop",
            chunks: [
              {
                delayMs: 10,
                event: {
                  type: "tool_call_started",
                  stepIndex: 0,
                  toolUseId: "tu-stream-stop",
                  toolName: "terminal_exec",
                  arguments: { command: "cargo test --workspace", cwd: "crates/agent-core" },
                },
              },
              {
                delayMs: 200,
                event: {
                  type: "tool_output_delta",
                  stepIndex: 0,
                  toolUseId: "tu-stream-stop",
                  channel: "stdout",
                  text: bulkLines,
                },
              },
              {
                delayMs: 200,
                event: {
                  type: "tool_output_delta",
                  stepIndex: 0,
                  toolUseId: "tu-stream-stop",
                  channel: "stdout",
                  text:
                    "test react_loop::streams_tool_output ... ok\n" +
                    "test terminal::flushes_stderr ... ok\n" +
                    "running integration suite...\n",
                },
              },
            ],
            holdOpen: true,
          },
        ],
      });
      await page.goto("/");

      const composer = page.getByLabel("输入消息");
      await composer.fill("跑全量工作区测试");
      await composer.press("Enter");

      const transcript = page.getByLabel("对话记录");
      const capsule = transcript.getByRole("button", { name: /正在运行 cargo test --workspace/ });
      await expect(capsule).toBeVisible();
      await expect(capsule).toHaveAttribute("aria-expanded", "true");
      await expect(capsule.locator(".animate-breathe")).toHaveCount(1);

      const execRow = transcript.getByRole("button", { name: /^运行 cargo test --workspace · crates\/agent-core/ });
      await expect(execRow).toHaveAttribute("aria-expanded", "true");
      const execDetail = page.getByRole("region", {
        name: "运行 cargo test --workspace · crates/agent-core 的详情",
      });
      await expect(execDetail).toBeVisible();
      await expect(execDetail.locator("[data-live-truncated]")).toHaveText("仅显示最近 64 KiB 输出");
      await expect(execDetail.locator("[data-live-truncated]")).toHaveClass(/text-fg-secondary/);
      await expect(execDetail.locator("[data-live-output]")).toContainText("running integration suite...");
      await expect(execDetail.locator("[data-live-output]")).not.toContainText("module-0000");

      // 无嵌套卡片边框与阴影，输出区限高可滚动并自动跟随底部，同时命令与截断提示留在顶部可见。
      const detailFrame = await execDetail.evaluate((el) => {
        const style = window.getComputedStyle(el);
        return { border: style.borderTopWidth, shadow: style.boxShadow };
      });
      expect(detailFrame).toEqual({ border: "0px", shadow: "none" });
      await expect(execDetail.locator("pre", { hasText: "$ cargo test --workspace" })).toBeVisible();
      const liveMetrics = await execDetail.locator("[data-live-output]").evaluate((el) => ({
        scrollTop: el.scrollTop,
        scrollHeight: el.scrollHeight,
        clientHeight: el.clientHeight,
      }));
      expect(liveMetrics.scrollHeight).toBeGreaterThan(liveMetrics.clientHeight);
      expect(liveMetrics.scrollTop).toBeGreaterThan(0);

      await settle(page);
      await saveAcceptanceScreenshot(page, testInfo, `t034-terminal-live-${scheme}.png`);

      // 中途点停止：呼吸点消失，仍可见已收到的实时文本，且工具行与说明保持中性灰。
      await page.getByRole("button", { name: "停止生成" }).click();
      await expect(transcript.getByText("已停止生成")).toBeVisible();
      await expect(transcript.getByRole("button", { name: /^已停止 1 步/ })).toBeVisible();
      await expect(transcript.locator(".animate-breathe")).toHaveCount(0);
      await expect(execRow.locator(".lucide-terminal")).toHaveClass(/text-fg-secondary/);
      await expect(execRow.locator(".lucide-terminal")).not.toHaveClass(/text-danger/);
      await expect(transcript.locator('[data-timeline-row="tool"] > p')).toHaveText("已中止");
      await expect(transcript.locator('[data-timeline-row="tool"] > p')).toHaveClass(/text-fg-secondary/);
      await expect(transcript.locator("[data-step-timeline] .text-danger")).toHaveCount(0);
      await expect(execDetail.locator("[data-live-output]")).toContainText("running integration suite...");
      expect(pageErrors).toEqual([]);
    });

    test("T-036 按步聚合时间轴：流中按步展开、审批卡折叠穿透聚焦拒绝、完成后自动收折与收尾正文去重", async ({
      page,
    }, testInfo) => {
      const pageErrors: string[] = [];
      page.on("pageerror", (error) => pageErrors.push(error.message));
      await installTauriMock(page, {
        platform: "windows",
        apiKeyConfigured: true,
        sendPlans: [
          {
            kind: "stream",
            sessionId: "sess-t036",
            runId: "run-t036",
            chunks: [],
            holdOpen: true,
          },
        ],
      });
      await page.goto("/");

      const composer = page.getByLabel("输入消息");
      await composer.fill("检查配置并运行测试");
      await composer.press("Enter");
      const transcript = page.getByLabel("对话记录");

      // Step 0：中间正文 + file_read。
      await emitMockEvent(page, "run-t036", {
        sessionId: "sess-t036",
        runId: "run-t036",
        seq: 10,
        type: "text_delta",
        stepIndex: 0,
        blockIndex: 0,
        delta: "先读取配置文件核对参数。",
      });
      await emitMockEvent(page, "run-t036", {
        sessionId: "sess-t036",
        runId: "run-t036",
        seq: 11,
        type: "tool_call_started",
        stepIndex: 0,
        toolUseId: "tu-read-cfg",
        toolName: "file_read",
        arguments: { path: "Cargo.toml" },
      });
      await emitMockEvent(page, "run-t036", {
        sessionId: "sess-t036",
        runId: "run-t036",
        seq: 12,
        type: "tool_call_finished",
        stepIndex: 0,
        toolUseId: "tu-read-cfg",
        toolName: "file_read",
        output: { content: [{ type: "text", text: "1| [workspace]" }], isError: false },
        durationMs: 6,
      });
      await emitMockEvent(page, "run-t036", {
        sessionId: "sess-t036",
        runId: "run-t036",
        seq: 13,
        type: "step_finished",
        stepIndex: 0,
        durationMs: 620,
        usage: { inputTokens: 300, outputTokens: 80 },
        stopReason: { kind: "tool_use" },
        model: "claude-sonnet-4-5",
      });

      // Step 1：先让用户手动收起外层时间轴，再触发 Step 1 的 pending 审批卡，验证折叠穿透与聚焦“拒绝”。
      await emitMockEvent(page, "run-t036", {
        sessionId: "sess-t036",
        runId: "run-t036",
        seq: 14,
        type: "step_started",
        stepIndex: 1,
      });
      await emitMockEvent(page, "run-t036", {
        sessionId: "sess-t036",
        runId: "run-t036",
        seq: 15,
        type: "text_delta",
        stepIndex: 1,
        blockIndex: 0,
        delta: "下面运行工作区测试验证。",
      });
      const liveCapsule = transcript.getByRole("button", { name: /正在生成/ });
      await expect(liveCapsule).toHaveAttribute("aria-expanded", "true");
      await liveCapsule.click();
      await expect(liveCapsule).toHaveAttribute("aria-expanded", "false");

      await emitMockEvent(page, "run-t036", {
        sessionId: "sess-t036",
        runId: "run-t036",
        seq: 16,
        type: "tool_call_started",
        stepIndex: 1,
        toolUseId: "tu-exec-test",
        toolName: "terminal_exec",
        arguments: { command: "cargo test -p agent-core" },
      });
      await emitMockEvent(page, "run-t036", {
        sessionId: "sess-t036",
        runId: "run-t036",
        seq: 17,
        type: "approval_requested",
        stepIndex: 1,
        toolUseId: "tu-exec-test",
        toolName: "terminal_exec",
        arguments: { command: "cargo test -p agent-core" },
        reason: "执行终端测试命令需要确认",
        riskLevel: "medium",
      });

      const approvalCard = transcript.locator('[data-step-timeline] [data-approval-card="tu-exec-test"]');
      await expect(approvalCard).toBeVisible();
      await expect(approvalCard.getByRole("button", { name: "拒绝" })).toBeFocused();
      // 审批挂起期间 terminal_exec 不保留空的“执行中”自动展开块。
      await expect(transcript.getByRole("button", { name: /^运行 cargo test -p agent-core/ })).toHaveAttribute(
        "aria-expanded",
        "false",
      );
      // 审批锁定期顶部汇总条切“等待审批”并置 aria-disabled=true，点击外层与第 2 步折叠按钮一律忽略，不关闭也不篡改记忆。
      const pausedCapsule = transcript.getByRole("button", { name: /^等待审批/ });
      await expect(pausedCapsule).toHaveAttribute("aria-expanded", "true");
      await expect(pausedCapsule).toHaveAttribute("aria-disabled", "true");
      await expect(pausedCapsule).toHaveCSS("cursor", "default");
      await pausedCapsule.click({ force: true });
      await expect(pausedCapsule).toHaveAttribute("aria-expanded", "true");
      await expect(approvalCard).toBeVisible();
      await settle(page);
      await saveAcceptanceScreenshot(page, testInfo, `t036-approval-penetrate-${scheme}.png`, { fullPage: true });

      // 点击“仅本次允许”后审批卡退场并解除锁定恢复“正在运行 ...”，恢复先前手动收折态，再手动展开观察第 3 步流式。
      await approvalCard.getByRole("button", { name: "仅本次允许" }).click();
      await expect(approvalCard).toHaveCount(0);
      const runningCapsule = transcript.getByRole("button", { name: /正在运行 cargo test -p agent-core/ });
      await expect(runningCapsule).toHaveAttribute("aria-expanded", "false");
      await expect(runningCapsule).toHaveCSS("cursor", "pointer");
      await runningCapsule.click();
      await expect(runningCapsule).toHaveAttribute("aria-expanded", "true");

      await emitMockEvent(page, "run-t036", {
        sessionId: "sess-t036",
        runId: "run-t036",
        seq: 18,
        type: "tool_call_finished",
        stepIndex: 1,
        toolUseId: "tu-exec-test",
        toolName: "terminal_exec",
        output: { content: [{ type: "text", text: "exit_code: 0\nstdout:\nok 42 passed\n" }], isError: false },
        durationMs: 850,
      });
      await emitMockEvent(page, "run-t036", {
        sessionId: "sess-t036",
        runId: "run-t036",
        seq: 19,
        type: "step_finished",
        stepIndex: 1,
        durationMs: 900,
        usage: { inputTokens: 450, outputTokens: 90 },
        stopReason: { kind: "tool_use" },
        model: "claude-sonnet-4-5",
      });
      await emitMockEvent(page, "run-t036", {
        sessionId: "sess-t036",
        runId: "run-t036",
        seq: 20,
        type: "step_started",
        stepIndex: 2,
      });
      await emitMockEvent(page, "run-t036", {
        sessionId: "sess-t036",
        runId: "run-t036",
        seq: 21,
        type: "text_delta",
        stepIndex: 2,
        blockIndex: 0,
        delta: "核验完成，配置与 42 项测试均通过。",
      });
      await settle(page);
      await saveAcceptanceScreenshot(page, testInfo, `t036-live-steps-${scheme}.png`, { fullPage: true });

      await emitMockEvent(page, "run-t036", {
        sessionId: "sess-t036",
        runId: "run-t036",
        seq: 22,
        type: "step_finished",
        stepIndex: 2,
        durationMs: 480,
        usage: { inputTokens: 500, outputTokens: 120 },
        stopReason: { kind: "end_turn" },
        model: "claude-sonnet-4-5",
      });
      await finishMockRun(page, "run-t036", "completed");

      // 本轮用户手动切换过外层为展开态，run_finished(completed) 尊重用户选择保持展开，但收尾步正文只在底部出现一次。
      const doneCapsule = transcript.getByRole("button", { name: /^已完成 3 步/ });
      await expect(doneCapsule).toHaveAttribute("aria-expanded", "true");
      await expect(transcript.getByText("核验完成，配置与 42 项测试均通过。")).toHaveCount(1);
      // 检查单步容器无嵌套卡片边框与阴影。
      const stepFrame = await transcript
        .locator('[data-timeline-step="run-t036:step:0"]')
        .evaluate((el) => {
          const style = window.getComputedStyle(el);
          return { border: style.borderTopWidth, shadow: style.boxShadow };
        });
      expect(stepFrame).toEqual({ border: "0px", shadow: "none" });
      // T-052：终态按步回溯视图外层展开时全部步骤已默认展开，无需再逐个点开。
      await expect(transcript.getByRole("button", { name: /^第 1 步/ })).toHaveAttribute("aria-expanded", "true");
      await expect(transcript.getByRole("button", { name: /^第 3 步/ })).toHaveAttribute("aria-expanded", "true");
      await settle(page);
      await saveAcceptanceScreenshot(page, testInfo, `t036-completed-expanded-${scheme}.png`, { fullPage: true });
      expect(pageErrors).toEqual([]);
    });

    test("T-038 超长模型名截断不挤压指标、单帧速率回落与 model_finished 审批前实时刷新", async ({
      page,
    }, testInfo) => {
      const pageErrors: string[] = [];
      page.on("pageerror", (error) => pageErrors.push(error.message));
      const longModel = "accounts/fireworks/models/deepseek-v3p1-very-long-snapshot-identifier-20261206";
      const now = Date.now();
      const metricsHistory: ChatMessageDto[] = [
        { id: "m-u1", role: "user", content: "对比两步模型指标与长模型名截断" },
        {
          id: "m-a1",
          role: "assistant",
          content: "两步均已核对完毕。",
          status: "completed",
          usage: { inputTokens: 3040, outputTokens: 220 },
          steps: [
            {
              id: "run-m:step:0",
              stepIndex: 0,
              model: longModel,
              durationMs: 2100,
              firstTokenMs: 380,
              modelDurationMs: 1380,
              stopReason: { kind: "tool_use" },
              usage: {
                inputTokens: 1240,
                outputTokens: 200,
                cacheReadTokens: 640,
                cacheCreationTokens: 120,
                reasoningTokens: 45,
              },
              thinkingText: "先核对模型快照与缓存命中统计",
              text: "正在读取本地状态并比对速率。",
              toolCalls: [
                {
                  toolUseId: "tu-m-read",
                  toolName: "file_read",
                  arguments: { path: "Cargo.toml" },
                  output: { content: [{ type: "text", text: "1| [workspace]" }], isError: false },
                  durationMs: 14,
                  status: "completed",
                },
              ],
              status: "completed",
            },
            {
              id: "run-m:step:1",
              stepIndex: 1,
              model: "claude-sonnet-4-5-20250929",
              durationMs: 520,
              firstTokenMs: 500,
              modelDurationMs: 500,
              stopReason: { kind: "end_turn" },
              usage: { inputTokens: 1800, outputTokens: 20 },
              text: "两步均已核对完毕。",
              toolCalls: [],
              status: "completed",
            },
          ],
        },
      ];

      await installTauriMock(page, {
        platform: "windows",
        apiKeyConfigured: true,
        initialSessions: [
          {
            id: "sess-t038",
            title: "模型指标与上下行 Token 核验",
            model: "claude-sonnet-4-5",
            createdAtMs: now - 5_000,
            updatedAtMs: now,
            isActive: false,
          },
        ],
        initialMessages: { "sess-t038": metricsHistory },
        sendPlans: [
          {
            kind: "stream",
            sessionId: "sess-t038",
            runId: "run-t038-live",
            chunks: [],
            holdOpen: true,
          },
        ],
      });
      await page.setViewportSize({ width: 920, height: 800 });
      await page.goto("/");

      const transcript = page.getByLabel("对话记录");
      const summaryBtn = transcript.getByRole("button", {
        name: /^已完成 2 步 2\.6s 147 tok\/s ↑\s*3\.0k ↓\s*220 缓存 52%$/,
      });
      await expect(summaryBtn).toBeVisible();
      await summaryBtn.click();

      const list = transcript.getByRole("list", { name: "执行步骤" }).first();
      const step1 = list.locator('[data-timeline-step="run-m:step:0"]');
      const step1Btn = step1.locator(":scope > button");
      const step1Model = step1Btn.locator("[data-step-model]");
      const step1Duration = step1Btn.locator("[data-step-duration]");
      const step1Metrics = step1Btn.locator("[data-step-metrics]");
      await expect(step1Model).toHaveText(longModel);
      await expect(step1Model).toHaveAttribute("title", longModel);
      await expect(step1Duration).toHaveText("2.1s");
      await expect(step1Metrics).toHaveText("首字 380ms 200 tok/s ↑1.2k ↓200 缓存 52%");

      const step2 = list.locator('[data-timeline-step="run-m:step:1"]');
      await expect(step2.locator("[data-step-model]")).toHaveText("claude-sonnet-4-5-20250929");
      await expect(step2.locator("[data-step-duration]")).toHaveText("520ms");
      await expect(step2.locator("[data-step-metrics]")).toHaveText("首字 500ms 40.0 tok/s ↑1.8k ↓20");

      // 校验双行结构化步头：首行超长模型名获充裕横向空间仅截断自身且不与右侧耗时重叠，次行首个微分组在首行下方与“第 1 步”左对齐且无溢出。
      const layout = await step1Btn.evaluate((btn) => {
        const labelEl = btn.querySelector("[data-step-label]");
        const modelEl = btn.querySelector("[data-step-model]");
        const durationEl = btn.querySelector("[data-step-duration]");
        const metricsEl = btn.querySelector("[data-step-metrics]");
        const firstGroupEl = metricsEl?.querySelector("[data-metric-group]");
        if (!labelEl || !modelEl || !durationEl || !metricsEl || !firstGroupEl) return null;
        const labelRect = labelEl.getBoundingClientRect();
        const modelRect = modelEl.getBoundingClientRect();
        const durationRect = durationEl.getBoundingClientRect();
        const metricsRect = metricsEl.getBoundingClientRect();
        const firstGroupRect = firstGroupEl.getBoundingClientRect();
        const btnStyle = window.getComputedStyle(btn);
        return {
          modelTruncated: modelEl.scrollWidth > modelEl.clientWidth,
          primaryNonOverlapping: modelRect.right <= durationRect.left + 1,
          metricsBelowPrimary: metricsRect.top >= modelRect.bottom - 1,
          metricsOverflow: metricsEl.scrollWidth > metricsEl.clientWidth,
          metricsAlignedWithLabel: Math.abs(firstGroupRect.left - labelRect.left) <= 2,
          btnBorder: btnStyle.borderTopWidth,
          btnShadow: btnStyle.boxShadow,
        };
      });
      expect(layout).toEqual({
        modelTruncated: true,
        primaryNonOverlapping: true,
        metricsBelowPrimary: true,
        metricsOverflow: false,
        metricsAlignedWithLabel: true,
        btnBorder: "0px",
        btnShadow: "none",
      });

      // T-052：终态全步默认展开，直接点开第 1 步推理详情。
      await expect(step1Btn).toHaveAttribute("aria-expanded", "true");
      await step1.getByRole("button", { name: /推理 先核对模型快照/ }).click();
      const detail = step1.getByRole("region", { name: "推理与 Token 详情" });
      await expect(detail.locator('dl[data-usage-section="identity"]')).toContainText(longModel);
      await expect(detail.locator('dl[data-usage-section="timing"]')).toContainText("380ms");
      await expect(detail.locator('dl[data-usage-section="timing"]')).toContainText("1.4s");
      await expect(detail.locator('dl[data-usage-section="timing"]')).toContainText("2.1s");
      await expect(detail.locator('dl[data-usage-section="timing"]')).toContainText("200.0 tok/s");
      await expect(detail.locator('dl[data-usage-section="tokens"]')).toContainText("1,240");
      await expect(detail.locator('dl[data-usage-section="tokens"]')).toContainText("200");
      await expect(detail.locator('dl[data-usage-section="tokens"]')).toContainText("640");
      await expect(detail.locator('dl[data-usage-section="tokens"]')).toContainText("120");
      await expect(detail.locator('dl[data-usage-section="tokens"]')).toContainText("45");

      // 发起实时流：切入按步视图验证 step_started 即时显示初始模型，model_finished 在审批挂起前即刻刷新快照模型、首字、速率与上下行 Token。
      const composer = page.getByLabel("输入消息");
      await composer.fill("运行一次需要审批的检查");
      await composer.press("Enter");

      const liveTimeline = transcript.locator('[data-step-timeline][data-timeline-view="process"]');
      await liveTimeline.getByRole("button", { name: "切换为按步查看" }).click();
      const liveStep = transcript.locator('[data-timeline-step="run-t038-live:step:0"]');
      await expect(liveStep.locator("[data-step-model]")).toHaveText("claude-sonnet-4-5");
      await expect(liveStep.locator(":scope > button .animate-breathe")).toHaveCount(1);

      await emitMockEvent(page, "run-t038-live", {
        sessionId: "sess-t038",
        runId: "run-t038-live",
        seq: 10,
        type: "model_finished",
        stepIndex: 0,
        model: "claude-sonnet-4-5-20250929",
        firstTokenMs: 420,
        modelDurationMs: 1420,
        usage: { inputTokens: 1240, outputTokens: 100 },
        stopReason: { kind: "tool_use" },
      });
      await emitMockEvent(page, "run-t038-live", {
        sessionId: "sess-t038",
        runId: "run-t038-live",
        seq: 11,
        type: "tool_call_started",
        stepIndex: 0,
        toolUseId: "tu-t038-exec",
        toolName: "terminal_exec",
        arguments: { command: "cargo test -p agent-core" },
      });
      await emitMockEvent(page, "run-t038-live", {
        sessionId: "sess-t038",
        runId: "run-t038-live",
        seq: 12,
        type: "approval_requested",
        stepIndex: 0,
        toolUseId: "tu-t038-exec",
        toolName: "terminal_exec",
        arguments: { command: "cargo test -p agent-core" },
        reason: "执行测试命令需要审批确认",
        riskLevel: "medium",
      });

      await expect(liveStep.locator("[data-step-model]")).toHaveText("claude-sonnet-4-5-20250929");
      await expect(liveStep.locator("[data-step-duration]")).toHaveText(/^\d+\.\ds$/);
      await expect(liveStep.locator(".animate-breathe")).toHaveCount(0);
      await expect(liveStep.locator("[data-step-metrics]")).toHaveText(
        "首字 420ms 100 tok/s ↑1.2k ↓100",
      );
      await expect(liveStep.locator('[data-approval-card="tu-t038-exec"]')).toBeVisible();

      await settle(page);
      await saveAcceptanceScreenshot(page, testInfo, `t038-metrics-${scheme}.png`, { fullPage: true });
      expect(pageErrors).toEqual([]);
    });

    test("T-040 实时动态计时、Anthropic 流首无 ↓0 与多步 stepIndex=1 审批暂停/恢复", async ({
      page,
    }, testInfo) => {
      const pageErrors: string[] = [];
      page.on("pageerror", (error) => pageErrors.push(error.message));
      await installTauriMock(page, {
        platform: "windows",
        apiKeyConfigured: true,
        sendPlans: [
          {
            kind: "stream",
            sessionId: "sess-t040-live",
            runId: "run-t040-live",
            chunks: [],
            holdOpen: true,
          },
        ],
      });
      await page.setViewportSize({ width: 920, height: 800 });
      await page.goto("/");

      const composer = page.getByLabel("输入消息");
      await composer.fill("排查全链路实时指标与多步审批");
      await composer.press("Enter");

      const transcript = page.getByLabel("对话记录");
      const status = transcript.locator('[data-step-timeline] > [data-timeline-header] > [role="status"]');
      // 流中切入按步视图验证全链路步级实时秒表、等待首字与多步审批暂停/恢复。
      await transcript.getByRole("button", { name: "切换为按步查看" }).click();
      const step0 = transcript.locator('[data-timeline-step="run-t040-live:step:0"]');

      // 1. 等待首字期间：顶部显示“等待模型响应”+ 跳动总耗时，步头次行显示跳动中的“等待首字 X.Xs”。
      await expect(status).toContainText("等待模型响应");
      const timing0 = step0.locator('[data-metric-group="timing"]');
      await expect(timing0).toContainText("等待首字");
      const initialWaitText = (await timing0.textContent()) ?? "";
      await expect
        .poll(
          async () => {
            const text = (await timing0.textContent()) ?? "";
            const match = /(\d+\.\d)s/.exec(text);
            return match ? Number(match[1]) : 0;
          },
          { timeout: 3000 },
        )
        .toBeGreaterThan(0.1);
      expect(initialWaitText).toContain("等待首字");

      // 2. Anthropic message_start 投影出的 model_progress 仅带上行与缓存读：顶部与步头均立即显示 ↑1.5k，严禁出现 ↓0。
      await emitMockEvent(page, "run-t040-live", {
        sessionId: "sess-t040-live",
        runId: "run-t040-live",
        seq: 10,
        type: "model_progress",
        stepIndex: 0,
        model: "claude-sonnet-4-5-20250929",
        usage: { inputTokens: 1500, cacheReadTokens: 1000 },
      });
      await expect(step0.locator("[data-step-model]")).toHaveText("claude-sonnet-4-5-20250929");
      await expect(status.locator('[data-token-scope="summary"]')).toHaveText("↑1.5k");
      await expect(status.locator('[data-token-direction="output"]')).toHaveCount(0);
      // T-056：运行态汇总条不展示回合平均速率与缓存命中率。
      await expect(status.locator('[data-rate-scope="turn"]')).toHaveCount(0);
      await expect(status.locator('[data-cache-scope="turn"]')).toHaveCount(0);
      await expect(step0.locator('[data-token-scope="step"]')).toHaveText("↑1.5k");
      await expect(step0.locator('[data-token-direction="output"]')).toHaveCount(0);
      await settle(page);
      await saveAcceptanceScreenshot(page, testInfo, `t040-live-progress-${scheme}.png`, { fullPage: true });

      // 3. 首字到达锁定精确 ms，完成第 1 步并进入第 2 步（stepIndex=1）触发工具与审批挂起。
      await emitMockEvent(page, "run-t040-live", {
        sessionId: "sess-t040-live",
        runId: "run-t040-live",
        seq: 11,
        type: "model_progress",
        stepIndex: 0,
        firstTokenMs: 320,
      });
      await expect(timing0).toHaveText("首字 320ms");
      await emitMockEvent(page, "run-t040-live", {
        sessionId: "sess-t040-live",
        runId: "run-t040-live",
        seq: 12,
        type: "step_finished",
        stepIndex: 0,
        durationMs: 1100,
        firstTokenMs: 320,
        modelDurationMs: 1020,
        usage: { inputTokens: 1500, outputTokens: 140, cacheReadTokens: 1000 },
        stopReason: { kind: "tool_use" },
        model: "claude-sonnet-4-5-20250929",
      });

      await emitMockEvent(page, "run-t040-live", {
        sessionId: "sess-t040-live",
        runId: "run-t040-live",
        seq: 13,
        type: "step_started",
        stepIndex: 1,
        model: "claude-sonnet-4-5-20250929",
      });
      await emitMockEvent(page, "run-t040-live", {
        sessionId: "sess-t040-live",
        runId: "run-t040-live",
        seq: 14,
        type: "tool_call_started",
        stepIndex: 1,
        toolUseId: "tu-step1-read",
        toolName: "file_read",
        arguments: { path: "Cargo.toml" },
      });
      await emitMockEvent(page, "run-t040-live", {
        sessionId: "sess-t040-live",
        runId: "run-t040-live",
        seq: 15,
        type: "tool_call_finished",
        stepIndex: 1,
        toolUseId: "tu-step1-read",
        toolName: "file_read",
        output: { content: [{ type: "text", text: "1| [workspace]" }], isError: false },
        durationMs: 120,
      });
      await emitMockEvent(page, "run-t040-live", {
        sessionId: "sess-t040-live",
        runId: "run-t040-live",
        seq: 16,
        type: "tool_call_started",
        stepIndex: 1,
        toolUseId: "tu-step1-exec",
        toolName: "terminal_exec",
        arguments: { command: "cargo test -p agent-core" },
      });

      const step1 = transcript.locator('[data-timeline-step="run-t040-live:step:1"]');
      const step1ExecRow = step1.getByRole("button", { name: /^运行 cargo test -p agent-core/ });
      // 等待第 2 步实时计时走过 0.3s 且待审工具自身计时走过 0.2s（高于 T-051 的 100ms 留白阈值）后再进入审批挂起，
      // 避免慢速 CI 上整步已超 0.3s 但工具刚启动 < 100ms 就挂起导致静态秒表按设计留白。
      await expect
        .poll(
          async () => {
            const stepText = (await step1.locator("[data-step-duration]").textContent()) ?? "";
            const stepMatch = /(\d+\.\d)s/.exec(stepText);
            const toolMetric = step1ExecRow.locator("[data-row-metric]");
            const toolText = (await toolMetric.count()) > 0 ? ((await toolMetric.textContent()) ?? "") : "";
            const toolMatch = /(\d+\.\d)s/.exec(toolText);
            const stepSec = stepMatch ? Number(stepMatch[1]) : 0;
            const toolSec = toolMatch ? Number(toolMatch[1]) : 0;
            return stepSec >= 0.3 && toolSec >= 0.2;
          },
          { timeout: 3000 },
        )
        .toBe(true);

      await emitMockEvent(page, "run-t040-live", {
        sessionId: "sess-t040-live",
        runId: "run-t040-live",
        seq: 17,
        type: "approval_requested",
        stepIndex: 1,
        toolUseId: "tu-step1-exec",
        toolName: "terminal_exec",
        arguments: { command: "cargo test -p agent-core" },
        reason: "执行测试命令需确认",
        riskLevel: "medium",
      });

      // 挂起期间：仅顶部汇总条显示唯一中性“等待审批”与呼吸点；步 1 右侧与待审工具行显示静态冻结耗时（无重复“等待审批”与呼吸点），
      // 先前已完成的 file_read 保留 120ms，且总耗时冻结不动。
      await expect(status).toContainText("等待审批");
      await expect(step1.locator("[data-step-duration]")).toHaveText(/^\d+\.\ds$/);
      await expect(step1.locator(".animate-breathe")).toHaveCount(0);
      await expect(step1ExecRow).toHaveAttribute("aria-expanded", "false");
      const step1ToolMetrics = step1.locator('[data-timeline-row="tool"] [data-row-metric]');
      await expect(step1ToolMetrics.nth(0)).toHaveText("120ms");
      await expect(step1ToolMetrics.nth(1)).toHaveText(/^\d+\.\ds$/);
      const warningsOutsideApprovalCard = await transcript.evaluate((root) =>
        Array.from(root.querySelectorAll(".text-warning")).filter(
          (node) => node.closest("[data-approval-card]") === null,
        ).length,
      );
      expect(warningsOutsideApprovalCard).toBe(0);

      const pausedSummaryDuration = (await status.locator("[data-summary-duration]").textContent()) ?? "";
      await page.waitForTimeout(500);
      await expect(status.locator("[data-summary-duration]")).toHaveText(pausedSummaryDuration);
      await settle(page);
      await saveAcceptanceScreenshot(page, testInfo, `t040-approval-paused-${scheme}.png`, { fullPage: true });

      // 批准第 2 步审批：tauri-mock 按待决 stepIndex=1 回传 approval_resolved，审批卡退场，步 1 秒表从暂停值连续续跑（绝不掉回 0.0s），且终端行自动展开。
      const step1Card = step1.locator('[data-approval-card="tu-step1-exec"]');
      await step1Card.getByRole("button", { name: "仅本次允许" }).click();
      await expect(step1Card).toHaveCount(0);
      await expect(status).toContainText("正在运行 cargo test -p agent-core");
      await expect(step1ExecRow).toHaveAttribute("aria-expanded", "true");
      const resumedStepDuration = await step1.locator("[data-step-duration]").textContent();
      const resumedSeconds = Number(/(\d+\.\d)s/.exec(resumedStepDuration ?? "")?.[1] ?? "0");
      expect(resumedSeconds).toBeGreaterThanOrEqual(0.3);

      await finishMockRun(page, "run-t040-live", "completed");
      // T-056：切入终态后，汇总条立即显现已完成第 1 步的加权平均纯生成速率与本轮缓存命中率。
      const finishedBtn = transcript.getByRole("button", { name: /^已完成 2 步/ });
      await expect(finishedBtn.locator('[data-rate-scope="turn"]')).toHaveText("200 tok/s");
      await expect(finishedBtn.locator('[data-rate-scope="turn"]')).toHaveAttribute(
        "title",
        "本轮平均速率 200.0 tok/s：下行 140 / 纯生成 700ms（统计 1 步）",
      );
      await expect(finishedBtn.locator('[data-cache-scope="turn"]')).toHaveText("缓存 67%");
      await expect(finishedBtn.locator('[data-cache-scope="turn"]')).toHaveAttribute(
        "title",
        "本轮缓存命中 67%：缓存读 1,000 / 上行 1,500（统计 1 步）",
      );
      expect(pageErrors).toEqual([]);
    });
    }

    test("T-040 三档视口（680×800 / 920×800 / 1280×800）双行步头对齐、大数字换行、极简步紧缩与 <dl> 详情网格", async ({
      page,
    }, testInfo) => {
      const pageErrors: string[] = [];
      page.on("pageerror", (error) => pageErrors.push(error.message));
      const longModel = "accounts/fireworks/models/deepseek-v3p1-very-long-snapshot-identifier-20261206";
      const now = Date.now();
      const responsiveHistory: ChatMessageDto[] = [
        { id: "m-r-u1", role: "user", content: "对比长模型名、超大 Token 与极简步在多视口下的对齐效果" },
        {
          id: "m-r-a1",
          role: "assistant",
          content: "三档视口下双行步头、微分组与 `<dl>` 详情网格核对完毕。",
          status: "completed",
          usage: { inputTokens: 129_690, outputTokens: 14_640 },
          steps: [
            {
              id: "run-vp:step:0",
              stepIndex: 0,
              model: longModel,
              durationMs: 4800,
              firstTokenMs: 1200,
              modelDurationMs: 4200,
              stopReason: { kind: "tool_use" },
              usage: {
                inputTokens: 128_450,
                outputTokens: 14_320,
                cacheReadTokens: 96_200,
                cacheCreationTokens: 12_800,
                reasoningTokens: 3_420,
              },
              thinkingText: "先汇总超长模型名与大数字指标下的排版表现",
              text: "正在核对大上下文步骤的计时与 Token 分项。",
              toolCalls: [
                {
                  toolUseId: "tu-vp-1",
                  toolName: "file_read",
                  arguments: { path: "docs/design/patterns.md" },
                  output: { content: [{ type: "text", text: "1| # 交互模式" }], isError: false },
                  durationMs: 18,
                  status: "completed",
                },
              ],
              status: "completed",
            },
            {
              id: "run-vp:step:1",
              stepIndex: 1,
              model: "claude-sonnet-4-5",
              durationMs: 1400,
              firstTokenMs: 320,
              modelDurationMs: 1320,
              stopReason: { kind: "tool_use" },
              usage: { inputTokens: 1240, outputTokens: 320 },
              toolCalls: [
                {
                  toolUseId: "tu-vp-2",
                  toolName: "file_list",
                  arguments: { path: "src/features/chat" },
                  output: { content: [{ type: "text", text: "StepTimeline.tsx" }], isError: false },
                  durationMs: 9,
                  status: "completed",
                },
              ],
              status: "completed",
            },
            {
              id: "run-vp:step:2",
              stepIndex: 2,
              durationMs: 500,
              text: "三档视口下双行步头、微分组与 `<dl>` 详情网格核对完毕。",
              toolCalls: [],
              status: "completed",
            },
          ],
        },
      ];

      await installTauriMock(page, {
        platform: "windows",
        apiKeyConfigured: true,
        initialSessions: [
          {
            id: "sess-t040-vp",
            title: "多视口双行步头核验",
            model: "claude-sonnet-4-5",
            createdAtMs: now - 5_000,
            updatedAtMs: now,
            isActive: false,
          },
        ],
        initialMessages: { "sess-t040-vp": responsiveHistory },
        sendPlans: [
          {
            kind: "stream",
            sessionId: "sess-t040-vp",
            runId: "run-vp-narrow-live",
            chunks: [],
            holdOpen: true,
          },
        ],
      });
      await page.setViewportSize({ width: 1280, height: 800 });
      await page.goto("/");

      const transcript = page.getByLabel("对话记录");
      const summaryBtn = transcript.getByRole("button", {
        name: /^已完成 3 步 6\.7s 3\.7k tok\/s ↑\s*130k ↓\s*14\.6k 缓存 75%$/,
      });
      // 指标带千级起缩写，悬浮 title 给出精确千分位与本轮速率/缓存统计说明（T-041 / T-056）。
      await expect(summaryBtn.locator('[data-rate-scope="turn"]')).toHaveAttribute(
        "title",
        "本轮平均速率 3660.0 tok/s：下行 14,640 / 纯生成 4.0s（统计 2 步）",
      );
      await expect(summaryBtn.locator('[data-token-direction="input"]')).toHaveAttribute("title", "上行 129,690");
      await expect(summaryBtn.locator('[data-token-direction="output"]')).toHaveAttribute("title", "下行 14,640");
      await expect(summaryBtn.locator('[data-cache-scope="turn"]')).toHaveAttribute(
        "title",
        "本轮缓存命中 75%：缓存读 96,200 / 上行 128,450 · 缓存写 12,800（统计 1 步）",
      );
      await summaryBtn.click();

      const list = transcript.getByRole("list", { name: "执行步骤" }).first();
      const step0 = list.locator('[data-timeline-step="run-vp:step:0"]');
      const step1 = list.locator('[data-timeline-step="run-vp:step:1"]');
      const step2 = list.locator('[data-timeline-step="run-vp:step:2"]');
      // T-052：终态点开外层已默认展开全部步骤，直接点开第 1 步推理 <dl> 详情核验三档视口排版。
      await expect(step0.locator(":scope > button")).toHaveAttribute("aria-expanded", "true");
      await step0.getByRole("button", { name: /推理 先汇总超长模型名/ }).click();
      await expect(step0.locator('dl[data-usage-section="tokens"]')).toBeVisible();
      await expect(step1.locator("[data-step-metrics]")).toBeVisible();
      // 极简第 3 步无 TTFT/速率/Token，严禁渲染次行 [data-step-metrics]。
      await expect(step2.locator("[data-step-metrics]")).toHaveCount(0);

      for (const vp of [
        { width: 680, height: 800 },
        { width: 920, height: 800 },
        { width: 1280, height: 800 },
      ]) {
        await page.setViewportSize(vp);
        await settle(page);

        const metrics = await page.evaluate(() => {
          const step0El = document.querySelector('[data-timeline-step="run-vp:step:0"]');
          const step1El = document.querySelector('[data-timeline-step="run-vp:step:1"]');
          const step2El = document.querySelector('[data-timeline-step="run-vp:step:2"]');
          if (!step0El || !step1El || !step2El) return null;

          const s0Label = step0El.querySelector("[data-step-label]")?.getBoundingClientRect();
          const s0Model = step0El.querySelector("[data-step-model]")?.getBoundingClientRect();
          const s0Dur = step0El.querySelector("[data-step-duration]")?.getBoundingClientRect();
          const s0FirstGroup = step0El
            .querySelector("[data-step-metrics] [data-metric-group]")
            ?.getBoundingClientRect();
          const s1FirstGroup = step1El
            .querySelector("[data-step-metrics] [data-metric-group]")
            ?.getBoundingClientRect();
          const s2Btn = step2El.querySelector(":scope > button")?.getBoundingClientRect();
          const detailSection = step0El
            .querySelector('section[aria-label="推理与 Token 详情"]')
            ?.getBoundingClientRect();
          const tokensDl = step0El
            .querySelector('dl[data-usage-section="tokens"]')
            ?.getBoundingClientRect();
          const summaryHeaderBtn = document.querySelector("[data-timeline-header] button");
          const mainEl = document.querySelector("main");
          const microGroups = Array.from(document.querySelectorAll("[data-metric-group]")).map((el) => {
            const style = window.getComputedStyle(el);
            return { border: style.borderTopWidth, shadow: style.boxShadow };
          });
          if (
            !s0Label ||
            !s0Model ||
            !s0Dur ||
            !s0FirstGroup ||
            !s1FirstGroup ||
            !s2Btn ||
            !detailSection ||
            !tokensDl ||
            !summaryHeaderBtn ||
            !mainEl
          ) {
            return null;
          }
          const summaryRect = summaryHeaderBtn.getBoundingClientRect();
          const mainRect = mainEl.getBoundingClientRect();
          return {
            pageHorizontalOverflow: document.documentElement.scrollWidth > window.innerWidth + 1,
            summaryFitsInsideMain: summaryRect.right <= mainRect.right + 1,
            summarySelfOverflow: summaryHeaderBtn.scrollWidth > summaryHeaderBtn.clientWidth + 1,
            modelWidth: Math.round(s0Model.width),
            primaryNonOverlapping: s0Model.right <= s0Dur.left + 1,
            step0AlignedWithLabel: Math.abs(s0FirstGroup.left - s0Label.left) <= 2,
            step0Step1Aligned: Math.abs(s0FirstGroup.left - s1FirstGroup.left) <= 2,
            minimalStepCompactHeight: s2Btn.height <= 32,
            tokensSectionUnclipped: tokensDl.bottom <= detailSection.bottom + 1,
            allMicroGroupsBorderless: microGroups.every((g) => g.border === "0px" && g.shadow === "none"),
          };
        });

        expect(metrics).not.toBeNull();
        expect(metrics?.pageHorizontalOverflow).toBe(false);
        expect(metrics?.summaryFitsInsideMain).toBe(true);
        expect(metrics?.summarySelfOverflow).toBe(false);
        expect(metrics?.modelWidth).toBeGreaterThanOrEqual(160);
        expect(metrics?.primaryNonOverlapping).toBe(true);
        expect(metrics?.step0AlignedWithLabel).toBe(true);
        expect(metrics?.step0Step1Aligned).toBe(true);
        expect(metrics?.minimalStepCompactHeight).toBe(true);
        expect(metrics?.tokensSectionUnclipped).toBe(true);
        expect(metrics?.allMicroGroupsBorderless).toBe(true);

        await saveAcceptanceScreenshot(page, testInfo, `t040-layout-${vp.width}-${scheme}.png`, { fullPage: true });
      }

      // 680×800 窄屏流式长无空格路径工具运行态：汇总条文案必须安全折行且不撑破容器或引起页面横向溢出。
      await page.setViewportSize({ width: 680, height: 800 });
      const composer = page.getByLabel("输入消息");
      await composer.fill("检查超长路径文件");
      await composer.press("Enter");
      const longPath =
        "crates/storage-sqlite/src/very_long_unspaced_session_projection_repository_implementation.rs";
      await emitMockEvent(page, "run-vp-narrow-live", {
        sessionId: "sess-t040-vp",
        runId: "run-vp-narrow-live",
        seq: 10,
        type: "tool_call_started",
        stepIndex: 0,
        toolUseId: "tu-vp-long-path",
        toolName: "file_read",
        arguments: { path: longPath },
      });
      const liveStatus = transcript.locator(
        '[data-step-timeline] > [data-timeline-header] > [role="status"]',
      );
      await expect(liveStatus).toContainText(longPath);
      await expect(liveStatus.locator("[data-summary-duration]")).toBeVisible();
      const narrowLiveLayout = await page.evaluate(() => {
        const statusBtn = document.querySelector(
          '[data-step-timeline] > [data-timeline-header] > [role="status"] > button',
        );
        const toggleBtn = document.querySelector(
          '[data-step-timeline][data-timeline-view="process"] [data-timeline-view-toggle]',
        );
        const mainEl = document.querySelector("main");
        if (!statusBtn || !toggleBtn || !mainEl) return null;
        const btnRect = statusBtn.getBoundingClientRect();
        const toggleRect = toggleBtn.getBoundingClientRect();
        const mainRect = mainEl.getBoundingClientRect();
        return {
          pageHorizontalOverflow: document.documentElement.scrollWidth > window.innerWidth + 1,
          buttonFitsInsideMain: btnRect.right <= mainRect.right + 1,
          toggleFitsInsideMain: toggleRect.right <= mainRect.right + 1,
          nonOverlapping: btnRect.right <= toggleRect.left + 1,
          buttonSelfOverflow: statusBtn.scrollWidth > statusBtn.clientWidth + 1,
        };
      });
      expect(narrowLiveLayout).toEqual({
        pageHorizontalOverflow: false,
        buttonFitsInsideMain: true,
        toggleFitsInsideMain: true,
        nonOverlapping: true,
        buttonSelfOverflow: false,
      });
      await liveStatus.scrollIntoViewIfNeeded();
      await settle(page);
      await saveAcceptanceScreenshot(page, testInfo, `t040-narrow-streaming-${scheme}.png`, { fullPage: true });
      await finishMockRun(page, "run-vp-narrow-live", "completed");
      expect(pageErrors).toEqual([]);
    });

    test("T-052 双模式展示：运行态过程叙事流、跨步探索收缩、超长前序折叠、克制视图切换与终态全步展开", async ({
      page,
    }, testInfo) => {
      const pageErrors: string[] = [];
      page.on("pageerror", (error) => pageErrors.push(error.message));
      await installTauriMock(page, {
        platform: "windows",
        apiKeyConfigured: true,
        sendPlans: [
          {
            kind: "stream",
            sessionId: "sess-t052",
            runId: "run-t052",
            chunks: [],
            holdOpen: true,
          },
        ],
      });
      await page.setViewportSize({ width: 920, height: 800 });
      await page.goto("/");

      const composer = page.getByLabel("输入消息");
      await composer.fill("修复时间轴展开体验并运行测试");
      await composer.press("Enter");
      const transcript = page.getByLabel("对话记录");

      // Step 0：思考 -> 中间正文 -> file_list + file_read；Step 1：短思考 + file_read（跨步合并进探索簇）。
      const base = { sessionId: "sess-t052", runId: "run-t052" };
      await emitMockEvent(page, "run-t052", { ...base, seq: 10, type: "step_started", stepIndex: 0, model: "claude-sonnet-4-5" });
      await emitMockEvent(page, "run-t052", { ...base, seq: 11, type: "thinking_delta", stepIndex: 0, blockIndex: 0, delta: "先确认时间轴模块分布" });
      await emitMockEvent(page, "run-t052", { ...base, seq: 12, type: "text_delta", stepIndex: 0, blockIndex: 1, delta: "我先检查时间轴与步骤折叠逻辑，定位问题所在。" });
      await emitMockEvent(page, "run-t052", { ...base, seq: 13, type: "tool_call_started", stepIndex: 0, toolUseId: "tu-list", toolName: "file_list", arguments: { path: "src/features/chat" } });
      await emitMockEvent(page, "run-t052", { ...base, seq: 14, type: "tool_call_finished", stepIndex: 0, toolUseId: "tu-list", toolName: "file_list", output: { content: [{ type: "text", text: "StepTimeline.tsx\nStepGroup.tsx" }], isError: false }, durationMs: 8 });
      await emitMockEvent(page, "run-t052", { ...base, seq: 15, type: "tool_call_started", stepIndex: 0, toolUseId: "tu-r1", toolName: "file_read", arguments: { path: "src/features/chat/StepTimeline.tsx" } });
      await emitMockEvent(page, "run-t052", { ...base, seq: 16, type: "tool_call_finished", stepIndex: 0, toolUseId: "tu-r1", toolName: "file_read", output: { content: [{ type: "text", text: "1| export function StepTimeline()" }], isError: false }, durationMs: 14 });
      await emitMockEvent(page, "run-t052", { ...base, seq: 17, type: "step_finished", stepIndex: 0, durationMs: 900, firstTokenMs: 280, modelDurationMs: 820, usage: { inputTokens: 1200, outputTokens: 160 }, stopReason: { kind: "tool_use" }, model: "claude-sonnet-4-5" });

      await emitMockEvent(page, "run-t052", { ...base, seq: 18, type: "step_started", stepIndex: 1, model: "claude-sonnet-4-5" });
      await emitMockEvent(page, "run-t052", { ...base, seq: 19, type: "thinking_delta", stepIndex: 1, blockIndex: 0, delta: "核对 StepGroup 默认展开条件" });
      await emitMockEvent(page, "run-t052", { ...base, seq: 20, type: "tool_call_started", stepIndex: 1, toolUseId: "tu-r2", toolName: "file_read", arguments: { path: "src/features/chat/StepGroup.tsx" } });
      await emitMockEvent(page, "run-t052", { ...base, seq: 21, type: "tool_call_finished", stepIndex: 1, toolUseId: "tu-r2", toolName: "file_read", output: { content: [{ type: "text", text: "1| export function StepGroup()" }], isError: false }, durationMs: 12 });
      await emitMockEvent(page, "run-t052", { ...base, seq: 22, type: "step_finished", stepIndex: 1, durationMs: 700, firstTokenMs: 240, modelDurationMs: 650, usage: { inputTokens: 1600, outputTokens: 120 }, stopReason: { kind: "tool_use" }, model: "claude-sonnet-4-5" });

      // Step 2：叙述正文 + file_edit（+1 -2 统计）+ 失败的 terminal_exec（保持展开）；Step 3：再次编辑并运行中的 terminal_exec。
      await emitMockEvent(page, "run-t052", { ...base, seq: 23, type: "step_started", stepIndex: 2, model: "claude-sonnet-4-5" });
      await emitMockEvent(page, "run-t052", { ...base, seq: 24, type: "text_delta", stepIndex: 2, blockIndex: 0, delta: "定位到 `computeStepAutoOpen` 折叠了多步完成态，现在修改并验证测试。" });
      await emitMockEvent(page, "run-t052", {
        ...base,
        seq: 25,
        type: "tool_call_started",
        stepIndex: 2,
        toolUseId: "tu-edit-1",
        toolName: "file_edit",
        arguments: {
          path: "src/features/chat/StepGroup.tsx",
          old_string: "if (totalSteps === 1) return true;\nreturn step.status === 'failed';",
          new_string: "return true;",
        },
      });
      await emitMockEvent(page, "run-t052", { ...base, seq: 26, type: "tool_call_finished", stepIndex: 2, toolUseId: "tu-edit-1", toolName: "file_edit", output: { content: [{ type: "text", text: "已替换 1 处" }], isError: false }, durationMs: 6 });
      await emitMockEvent(page, "run-t052", { ...base, seq: 27, type: "tool_call_started", stepIndex: 2, toolUseId: "tu-test-1", toolName: "terminal_exec", arguments: { command: "bun run test -- StepTimeline" } });
      await emitMockEvent(page, "run-t052", { ...base, seq: 28, type: "tool_call_finished", stepIndex: 2, toolUseId: "tu-test-1", toolName: "terminal_exec", output: { content: [{ type: "text", text: "exit_code: 1\nstderr:\nFAIL StepTimeline > old assertion\n" }], isError: true }, durationMs: 840 });
      await emitMockEvent(page, "run-t052", { ...base, seq: 29, type: "step_finished", stepIndex: 2, durationMs: 1200, firstTokenMs: 310, modelDurationMs: 350, usage: { inputTokens: 2100, outputTokens: 210 }, stopReason: { kind: "tool_use" }, model: "claude-sonnet-4-5" });

      await emitMockEvent(page, "run-t052", { ...base, seq: 30, type: "step_started", stepIndex: 3, model: "claude-sonnet-4-5" });
      await emitMockEvent(page, "run-t052", { ...base, seq: 31, type: "text_delta", stepIndex: 3, blockIndex: 0, delta: "同步更新 1 条旧测试断言后再验证。" });
      await emitMockEvent(page, "run-t052", { ...base, seq: 32, type: "tool_call_started", stepIndex: 3, toolUseId: "tu-test-2", toolName: "terminal_exec", arguments: { command: "bun run test" } });
      await emitMockEvent(page, "run-t052", { ...base, seq: 33, type: "tool_output_delta", stepIndex: 3, toolUseId: "tu-test-2", channel: "stdout", text: "✓ StepTimeline (43 tests)\n✓ process-projection (6 tests)\n" });

      // 断言运行态默认过程叙事流：无“第 K 步”步头，跨步探索自动收成单行，编辑附 +1 -2，失败与运行中终端均清晰可见。
      const timeline = transcript.locator("[data-step-timeline]");
      await expect(timeline).toHaveAttribute("data-timeline-view", "process");
      await expect(timeline.locator("[data-timeline-step]")).toHaveCount(0);
      await expect(timeline.getByRole("button", { name: /^已查阅 2 个文件、1 个目录/ })).toHaveAttribute(
        "aria-expanded",
        "false",
      );
      await expect(
        timeline.getByRole("button", { name: /^编辑 src\/features\/chat\/StepGroup\.tsx/ }).locator("[data-tool-stats]"),
      ).toHaveText("+1 -2");
      await expect(timeline.getByRole("button", { name: /^运行 bun run test -- StepTimeline/ })).toHaveAttribute(
        "aria-expanded",
        "true",
      );
      await expect(timeline.getByRole("button", { name: /^运行 bun run test\b/ }).last()).toHaveAttribute(
        "aria-expanded",
        "true",
      );
      // 校验右上“按步”切换按钮极简克制：零边框、零阴影。
      const toggleBtn = timeline.locator("[data-timeline-view-toggle]");
      await expect(toggleBtn).toBeVisible();
      const toggleStyle = await toggleBtn.evaluate((el) => {
        const s = window.getComputedStyle(el);
        return { border: s.borderTopWidth, shadow: s.boxShadow };
      });
      expect(toggleStyle).toEqual({ border: "0px", shadow: "none" });
      await settle(page);
      await assertChatLayoutInvariants(page);
      await saveAcceptanceScreenshot(page, testInfo, `t052-live-process-${scheme}.png`, { fullPage: true });

      // 追加若干步触发超长前序按需折叠（>= 10 语义块），截图验证“更早过程”收折与展开。
      await emitMockEvent(page, "run-t052", { ...base, seq: 34, type: "tool_call_finished", stepIndex: 3, toolUseId: "tu-test-2", toolName: "terminal_exec", output: { content: [{ type: "text", text: "exit_code: 0\nstdout:\nall passed\n" }], isError: false }, durationMs: 600 });
      await emitMockEvent(page, "run-t052", { ...base, seq: 35, type: "step_finished", stepIndex: 3, durationMs: 900, usage: { inputTokens: 2400, outputTokens: 180 }, stopReason: { kind: "tool_use" }, model: "claude-sonnet-4-5" });
      for (let s = 4; s <= 7; s += 1) {
        await emitMockEvent(page, "run-t052", { ...base, seq: 30 + s * 3, type: "step_started", stepIndex: s, model: "claude-sonnet-4-5" });
        await emitMockEvent(page, "run-t052", { ...base, seq: 31 + s * 3, type: "text_delta", stepIndex: s, blockIndex: 0, delta: `追加核查阶段 ${s - 3} 完成。` });
        if (s < 7) {
          await emitMockEvent(page, "run-t052", { ...base, seq: 32 + s * 3, type: "step_finished", stepIndex: s, durationMs: 200, usage: { inputTokens: 500, outputTokens: 50 }, stopReason: { kind: "tool_use" }, model: "claude-sonnet-4-5" });
        }
      }
      const olderBtn = timeline.getByRole("button", { name: /^更早过程/ });
      await expect(olderBtn).toBeVisible();
      await expect(olderBtn).toHaveAttribute("aria-expanded", "false");
      await settle(page);
      await saveAcceptanceScreenshot(page, testInfo, `t052-long-run-folded-${scheme}.png`, { fullPage: true });

      // 结束大循环：自动收折为单行完成汇总条（隐藏切换按钮），末步纯正文铺底；点开汇总条自动切入按步回溯视图且全部步骤展开。
      await emitMockEvent(page, "run-t052", { ...base, seq: 80, type: "step_finished", stepIndex: 7, durationMs: 260, usage: { inputTokens: 600, outputTokens: 90 }, stopReason: { kind: "end_turn" }, model: "claude-sonnet-4-5" });
      await finishMockRun(page, "run-t052", "completed");

      const doneCapsule = transcript.getByRole("button", { name: /^已完成 8 步/ });
      await expect(doneCapsule).toHaveAttribute("aria-expanded", "false");
      await expect(timeline.locator("[data-timeline-view-toggle]")).toHaveCount(0);
      await expect(transcript.getByText("追加核查阶段 4 完成。")).toHaveCount(1);

      await doneCapsule.click();
      await expect(timeline).toHaveAttribute("data-timeline-view", "steps");
      await expect(timeline.locator("[data-timeline-step]")).toHaveCount(8);
      for (let i = 1; i <= 8; i += 1) {
        await expect(timeline.getByRole("button", { name: new RegExp(`^第 ${i} 步`) })).toHaveAttribute(
          "aria-expanded",
          "true",
        );
      }
      await settle(page);
      await saveAcceptanceScreenshot(page, testInfo, `t052-completed-all-open-${scheme}.png`, { fullPage: true });
      expect(pageErrors).toEqual([]);
    });
  });
}
