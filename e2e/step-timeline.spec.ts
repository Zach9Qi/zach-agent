import { expect, test } from "@playwright/test";
import type { Page } from "@playwright/test";

import type { ChatMessageDto } from "../src/types/chat";
import { emitMockEvent, installTauriMock } from "./tauri-mock";

// T-019 历史步骤与实时工具步骤的端到端路径；亮/暗两种外观各跑一遍并留存截图供 A4 视觉核验。
const HISTORY: ChatMessageDto[] = [
  { id: "m-u1", role: "user", content: "读取配置并总结" },
  {
    id: "m-a1",
    role: "assistant",
    content: "配置正常，入口在 README。",
    status: "completed",
    usage: { inputTokens: 1100, outputTokens: 300 },
    steps: [
      {
        id: "run-g:step:0",
        stepIndex: 0,
        model: "claude-sonnet-4-5",
        durationMs: 1500,
        stopReason: { kind: "tool_use" },
        usage: { inputTokens: 900, outputTokens: 200 },
        thinkingText: "先读 README，再执行环境检查",
        hasRedactedThinking: true,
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
        stopReason: { kind: "end_turn" },
        usage: { inputTokens: 200, outputTokens: 100 },
        hasRedactedThinking: true,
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

// T-032 内置工具语义化展示：file_edit 入参差异与 terminal_exec 非 0 退出码，出参格式取自 crates/tool-fs 与 tool-terminal。
const BUILTIN_HISTORY: ChatMessageDto[] = [
  { id: "m-u1", role: "user", content: "修复失败的测试" },
  {
    id: "m-a1",
    role: "assistant",
    content: "已修改 src/lib.rs，测试仍有 1 个失败。",
    status: "completed",
    usage: { inputTokens: 800, outputTokens: 200 },
    steps: [
      {
        id: "run-b:step:0",
        stepIndex: 0,
        model: "claude-sonnet-4-5",
        durationMs: 2400,
        stopReason: { kind: "end_turn" },
        usage: { inputTokens: 800, outputTokens: 200 },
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
    ],
  },
];

for (const scheme of ["light", "dark"] as const) {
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
      await expect(transcript.getByText("配置正常，入口在 README。")).toBeVisible();
      const capsule = transcript.getByRole("button", { name: /已完成 2 步 · 3\.2s · 1\.4k tokens/ });
      await expect(capsule).toBeVisible();
      const capsuleBox = await capsule.boundingBox();
      expect(capsuleBox?.height).toBe(32);
      await settle(page);
      await page.screenshot({ path: testInfo.outputPath(`t019-capsule-${scheme}.png`) });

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
      await expect(list.getByRole("listitem")).toHaveCount(4);

      await list.getByRole("button", { name: /run_cmd env/ }).click();
      const io = page.getByRole("region", { name: "run_cmd env 的详情" });
      await expect(io).toBeVisible();
      await expect(io).toContainText('"api_key": "[REDACTED]"');
      await expect(io).toContainText("TOKEN=[REDACTED]");
      expect(await io.evaluate((el) => window.getComputedStyle(el).fontFamily)).toMatch(/mono|Consolas|Menlo/i);

      await list.getByRole("button", { name: /推理 先读 README/ }).click();
      await expect(page.getByRole("region", { name: "推理与 Token 详情" }).first()).toContainText(
        "部分推理内容已由模型加密，无法查看",
      );

      const failedCapsule = transcript.getByRole("button", { name: /未完成 1 步/ });
      await failedCapsule.click();
      await expect(transcript.getByText("执行失败")).toBeVisible();
      await expect(transcript.getByText("上游拒绝 [REDACTED]")).toBeVisible();
      await settle(page);
      await page.screenshot({ path: testInfo.outputPath(`t019-timeline-${scheme}.png`), fullPage: true });

      const html = await page.content();
      expect(html).not.toMatch(/opaque|signature|sk-ant-|ghp_/);
      expect(pageErrors).toEqual([]);
    });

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
      await expect(status).toHaveText("正在执行 grep unwrap");
      const capsule = transcript.getByRole("button", { name: /正在执行 grep unwrap/ });
      await expect(capsule.locator(".animate-breathe")).toHaveCount(1);
      await capsule.click();
      await settle(page);
      await page.screenshot({ path: testInfo.outputPath(`t019-running-${scheme}.png`) });

      await page.getByRole("button", { name: "停止生成" }).click();
      await expect(transcript.getByText("已停止生成")).toBeVisible();
      await expect(transcript.getByRole("button", { name: /^已停止 1 步/ })).toBeVisible();
      await expect(transcript.locator(".animate-breathe")).toHaveCount(0);
      const toolRow = transcript.getByRole("button", { name: /^grep unwrap/ });
      // 用户主动停止不是故障：被打断的工具行与“已中止”说明保持中性灰，时间轴内不出现 text-danger。
      await expect(toolRow.locator(".lucide-wrench")).toHaveClass(/text-fg-secondary/);
      await expect(toolRow.locator(".lucide-wrench")).not.toHaveClass(/text-danger/);
      // 出参等宽块（收折中）用 pre 渲染，这里只取行下方的说明文字。
      await expect(transcript.locator("p", { hasText: "已中止" })).toBeVisible();
      await expect(transcript.locator("[data-step-timeline] .text-danger")).toHaveCount(0);
      await settle(page);
      await page.screenshot({ path: testInfo.outputPath(`t019-cancelled-${scheme}.png`) });

      // T-026：被打断的工具收口为 cancelled，未收到出参，展开区以“已中止”占位而非“无输出”。
      await toolRow.click();
      const io = page.getByRole("region", { name: "grep unwrap 的详情" });
      await expect(io).toBeVisible();
      await expect(io).toContainText("已中止");
      await expect(io).not.toContainText("无输出");
      await expect(transcript.locator("[data-step-timeline] .text-danger")).toHaveCount(0);
      await settle(page);
      await page.screenshot({ path: testInfo.outputPath(`t026-running-stop-${scheme}.png`) });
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
      await expect(capsule).toBeVisible();
      await capsule.click();
      const list = transcript.getByRole("list", { name: "执行步骤" });
      await expect(list).toBeVisible();
      // 推理行 + 报错工具行 + 中性中止行。
      const rows = list.getByRole("listitem");
      await expect(rows).toHaveCount(3);
      const toolItem = list.locator('[data-timeline-row="tool"]');
      await expect(toolItem.locator(".lucide-wrench")).toHaveClass(/text-danger/);
      await expect(toolItem.locator("p", { hasText: "退出码 101" })).toHaveClass(/text-danger/);
      const abortedItem = list.locator('[data-timeline-row="abnormal"]');
      await expect(abortedItem).toContainText("已中止");
      await expect(abortedItem.locator(".text-danger")).toHaveCount(0);
      await expect(abortedItem.locator(".lucide-circle-slash")).toHaveClass(/text-fg-secondary/);
      await settle(page);
      await page.screenshot({ path: testInfo.outputPath(`t026-error-stop-${scheme}.png`) });
      expect(pageErrors).toEqual([]);
    });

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
      await transcript.getByRole("button", { name: /^已完成 1 步/ }).click();
      const list = transcript.getByRole("list", { name: "执行步骤" });
      await expect(list).toBeVisible();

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
        els.map((el) => window.getComputedStyle(el).backgroundColor),
      );
      expect(new Set(lineBackgrounds)).toEqual(new Set(["rgba(0, 0, 0, 0)"]));
      await settle(page);
      await page.screenshot({ path: testInfo.outputPath(`t032-edit-diff-${scheme}.png`), fullPage: true });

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
      await page.screenshot({ path: testInfo.outputPath(`t032-terminal-error-${scheme}.png`), fullPage: true });
      expect(pageErrors).toEqual([]);
    });
  });
}
