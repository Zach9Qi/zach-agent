import { expect, test } from "@playwright/test";

import type { ChatMessageDto } from "../src/types/ipc-chat";
import {
  expectNoRuntimeErrors,
  getTranscript,
  resolveCssTokenColor,
  sendChatMessage,
  settleTransitions,
  trackPageErrors,
} from "./helpers";
import { assertChatLayoutInvariants } from "./layout-invariants";
import { DUAL_SCHEMES, saveAcceptanceScreenshot } from "./screenshot";
import { emitMockEvent, finishMockRun, installTauriMock } from "./tauri-mock";

// T-019/T-032/T-040/T-052 步骤时间轴核心视觉锚点（亮/暗双模式均执行）；
// 实时流式交互、截断滚动与动态计时用例拆分在同目录 e2e/step-timeline-live.spec.ts。
const HISTORY: ChatMessageDto[] = [
  { id: "m-u1", role: "user", content: "读取配置并总结", createdAtMs: 1_733_200_000_000 },
  {
    id: "m-a1",
    role: "assistant",
    content: "先读取 README 并检查当前环境变量。\n\n配置正常，入口在 README。",
    createdAtMs: 1_733_200_003_200,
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
  { id: "m-u2", role: "user", content: "再试一次", createdAtMs: 1_733_200_010_000 },
  {
    id: "run-h:step:0",
    role: "assistant",
    content: "",
    createdAtMs: 1_733_200_010_050,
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

// T-032 内置工具语义化展示：edit 入参差异与 exec 非 0 退出码。
const BUILTIN_HISTORY: ChatMessageDto[] = [
  { id: "m-u1", role: "user", content: "修复失败的测试", createdAtMs: 1_733_200_020_000 },
  {
    id: "m-a1",
    role: "assistant",
    content: "先修改 total 求和逻辑再跑测试。\n\n已修改 src/lib.rs，测试仍有 1 个失败。",
    createdAtMs: 1_733_200_025_000,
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
            toolName: "edit",
            arguments: {
              path: "src/lib.rs",
              edits: [
                {
                  old: "fn total(items: &[u32]) -> u32 {\n    items.iter().count() as u32\n}",
                  new: "fn total(items: &[u32]) -> u32 {\n    items.iter().sum()\n}",
                },
              ],
            },
            output: { content: [{ type: "text", text: "已在 src/lib.rs 中替换 1 处匹配（共 58 字节）" }], isError: false },
            durationMs: 4,
            status: "completed",
          },
          {
            toolUseId: "tu-test",
            toolName: "exec",
            arguments: { command: "cargo test", cwd: "crates/core" },
            output: {
              content: [
                {
                  type: "text",
                  text: "exit 101\nrunning 3 tests\ntest total_sums ... FAILED\nerror: test failed, to rerun pass `--lib`\n",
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
      const errors = trackPageErrors(page);
      const now = Date.now();
      await installTauriMock(page, {
        platform: "windows",
        apiKeyConfigured: true,
        initialSessions: [
          {
            id: "sess-steps",
            title: "读取配置并总结",
            model: "claude-sonnet-4-5",
            approvalMode: "auto_edit",
            createdAtMs: now - 5_000,
            updatedAtMs: now,
            isActive: false,
          },
        ],
        initialMessages: { "sess-steps": HISTORY },
      });
      await page.goto("/");

      const transcript = getTranscript(page);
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
      await settleTransitions(page);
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

      // T-052：多步完成态点开外层后全部步骤默认展开；检查双行步头、微分组、会话指标带与末步去重。
      const step1Btn = list.getByRole("button", {
        name: /^第 1 步 claude-sonnet-4-5 1\.5s 首字 420ms 200 tok\/s ↑\s*900 ↓\s*200 缓存 47%$/,
      });
      const step2Btn = list.getByRole("button", {
        name: /^第 2 步 claude-sonnet-4-5 1\.7s 首字 300ms 100 tok\/s ↑\s*200 ↓\s*100$/,
      });
      await expect(step1Btn).toHaveAttribute("aria-expanded", "true");
      await expect(step2Btn).toHaveAttribute("aria-expanded", "true");
      await expect(step1Btn.locator('[data-metric-group="cache"]')).toHaveAttribute(
        "title",
        "缓存命中 47%：缓存读 420 / 上行 900 · 缓存写 80",
      );
      await expect(step2Btn.locator('[data-metric-group="cache"]')).toHaveCount(0);
      await expect(page.getByRole("banner").locator("[data-session-cache]")).toHaveCount(0);

      const sessionMetrics = page.locator("[data-composer-dock] [data-session-metrics]");
      await expect(sessionMetrics).toBeVisible();
      await expect(sessionMetrics.locator("[data-session-duration]")).toHaveText("耗时 3.3s");
      await expect(sessionMetrics.locator("[data-session-duration]")).toHaveAttribute(
        "title",
        "本会话累计执行耗时 3.3s（统计 3 步）",
      );
      await expect(sessionMetrics.locator("[data-session-rate]")).toHaveText("150 tok/s");
      await expect(sessionMetrics.locator("[data-session-rate]")).toHaveAttribute(
        "title",
        "本会话平均速率 150.0 tok/s：下行 300 / 纯生成 2.0s（统计 2 步）",
      );
      await expect(sessionMetrics.locator("[data-session-cache]")).toHaveText("缓存命中 47%");
      await expect(sessionMetrics.locator("[data-session-cache]")).toHaveAttribute(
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

      await settleTransitions(page);
      await saveAcceptanceScreenshot(page, testInfo, `t019-timeline-${scheme}.png`, { fullPage: true });

      // 仅扫描 body 内业务 DOM，避免 Vite dev server 内联进 <head><style> 的第三方样式注释（如 xterm.css 中的 "opaque"）误报。
      const bodyHtml = await page.locator("body").innerHTML();
      expect(bodyHtml).not.toMatch(/opaque|signature|sk-ant-|ghp_/);
      expectNoRuntimeErrors(errors);
    });

    test("内置工具：edit 灰阶差异与 exec 非 0 退出码", async ({ page }, testInfo) => {
      const errors = trackPageErrors(page);
      const now = Date.now();
      await installTauriMock(page, {
        platform: "windows",
        apiKeyConfigured: true,
        initialSessions: [
          {
            id: "sess-builtin",
            title: "修复失败的测试",
            model: "claude-sonnet-4-5",
            approvalMode: "auto_edit",
            createdAtMs: now - 5_000,
            updatedAtMs: now,
            isActive: false,
          },
        ],
        initialMessages: { "sess-builtin": BUILTIN_HISTORY },
      });
      await page.goto("/");

      const dangerColor = await resolveCssTokenColor(page, "--danger", "color");
      const secondaryColor = await resolveCssTokenColor(page, "--fg-secondary", "color");

      const transcript = getTranscript(page);
      await transcript.getByRole("button", { name: /^已完成 2 步/ }).click();
      const list = transcript.getByRole("list", { name: "执行步骤" });
      await expect(list).toBeVisible();
      await expect(list.getByRole("button", { name: /^第 1 步/ })).toHaveAttribute("aria-expanded", "true");

      const editRow = list.getByRole("button", { name: /^编辑 src\/lib\.rs/ });
      await expect(editRow.locator("svg").first()).toHaveCSS("color", secondaryColor);
      await editRow.click();
      const editDetail = page.getByRole("region", { name: "编辑 src/lib.rs 的详情" });
      await expect(editDetail).toBeVisible();
      await expect(editDetail).not.toContainText("edit");
      const splitLayout = editDetail.locator('[data-diff-layout="split"]');
      const unifiedLayout = editDetail.locator('[data-diff-layout="unified"]');
      await expect(splitLayout).toBeVisible();
      await expect(unifiedLayout).toBeHidden();
      await expect(splitLayout.locator(".hljs-keyword").first()).toHaveText("fn");
      const syntaxKeywordColor = await resolveCssTokenColor(page, "--syntax-keyword", "color");
      await expect(splitLayout.locator(".hljs-keyword").first()).toHaveCSS("color", syntaxKeywordColor);

      const frame = await editDetail.evaluate((el) => {
        const style = window.getComputedStyle(el);
        const viewport = el.querySelector("[data-diff-viewport]") as HTMLElement | null;
        return {
          border: style.borderTopWidth,
          shadow: style.boxShadow,
          horizontalOverflow: viewport ? viewport.scrollWidth - viewport.clientWidth : 0,
        };
      });
      expect(frame).toEqual({ border: "0px", shadow: "none", horizontalOverflow: 0 });

      const splitLineBackgrounds = await splitLayout.locator("[data-diff-line]").evaluateAll((els) =>
        els.map((el) => ({
          kind: (el as HTMLElement).dataset.diffLine,
          bg: window.getComputedStyle(el).backgroundColor,
        })),
      );
      expect(splitLineBackgrounds).toHaveLength(6);
      for (const item of splitLineBackgrounds) {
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

      // 先在 auto 模式下验证视口缩窄时（@container < 640px）自动切单栏，并实测 640~671px 临界区间。
      const diffContainer = editDetail.locator("[data-responsive-diff]");
      const prevViewport = page.viewportSize();
      await page.setViewportSize({ width: 680, height: 800 });
      await expect(unifiedLayout).toBeVisible();
      await expect(splitLayout).toBeHidden();

      const narrowBox = await diffContainer.boundingBox();
      if (narrowBox) {
        const firstAttemptWidth = Math.round(680 - narrowBox.width + 652);
        await page.setViewportSize({ width: firstAttemptWidth, height: 800 });
        const firstAttemptBox = await diffContainer.boundingBox();
        if (firstAttemptBox && (firstAttemptBox.width < 640 || firstAttemptBox.width >= 672)) {
          await page.setViewportSize({
            width: Math.round(firstAttemptWidth + (652 - firstAttemptBox.width)),
            height: 800,
          });
        }
        const boundaryBox = await diffContainer.boundingBox();
        expect(boundaryBox?.width).toBeGreaterThanOrEqual(640);
        expect(boundaryBox?.width).toBeLessThan(672);
        await expect(splitLayout).toBeVisible();
        await expect(unifiedLayout).toBeHidden();
      }

      // 在 640~671px 边界宽度的 auto 态首次点击开关即应立即切为单栏 Unified（无需点两次）。
      await editDetail.locator("[data-diff-layout-toggle]").click();
      await expect(editDetail.locator('[data-diff-layout="split"]')).toHaveCount(0);
      const lockedUnified = editDetail.locator('[data-diff-layout="unified"]');
      await expect(lockedUnified).toBeVisible();
      await expect(lockedUnified.locator("[data-diff-line]")).toHaveText([
        "  fn total(items: &[u32]) -> u32 {",
        "-     items.iter().count() as u32",
        "+     items.iter().sum()",
        "  }",
      ]);
      await expect(lockedUnified.locator(".diff-inline-del").first()).toHaveText("count");
      await expect(lockedUnified.locator(".diff-inline-add").first()).toHaveText("sum");

      await editDetail.locator("[data-diff-layout-toggle]").click();
      if (prevViewport) {
        await page.setViewportSize(prevViewport);
      }
      await expect(editDetail.locator('[data-diff-layout="split"]')).toBeVisible();
      await expect(editDetail).toContainText("已在 src/lib.rs 中替换 1 处匹配");
      await settleTransitions(page);
      await saveAcceptanceScreenshot(page, testInfo, `t032-edit-diff-${scheme}.png`, { fullPage: true });

      await editRow.click();
      const execItem = list.locator('[data-timeline-row="tool"]', { hasText: "运行 cargo test" });
      const execRow = execItem.getByRole("button");
      await expect(execRow).toHaveAccessibleName(/^运行 cargo test · crates\/core/);
      await expect(execRow.locator("svg").first()).toHaveCSS("color", dangerColor);
      const execStatus = execRow.locator("[data-tool-status]");
      await expect(execStatus).toHaveText("退出码 101");
      await expect(execStatus).toHaveCSS("color", dangerColor);
      await expect(execItem.locator(":scope > p")).toHaveCount(0);
      await execRow.click();
      const execDetail = page.getByRole("region", { name: "运行 cargo test · crates/core 的详情" });
      await expect(execDetail).toBeVisible();
      await expect(execDetail).toHaveAttribute("data-inline-terminal");
      await expect(execDetail.locator("[data-inline-terminal-prompt]")).toHaveText("➜ crates/core");
      await expect(execDetail.locator("[data-inline-terminal-prompt]")).toHaveAttribute(
        "title",
        /crates\\core$/,
      );
      await expect(execDetail.locator("code", { hasText: "cargo test" })).toBeVisible();
      await expect(execDetail.getByRole("button", { name: "复制命令" })).toBeVisible();
      // 退出码仅在触发行右侧单处标红呈现，展开后的终端视口内不再重复印第二份。
      await expect(execDetail.getByText("退出码 101")).toHaveCount(0);
      await expect(execItem.getByText("退出码 101", { exact: true })).toHaveCount(1);
      await expect(execDetail).not.toContainText("exec");
      await expect(execDetail.getByText("stdout", { exact: true })).toHaveCount(0);
      await expect(execDetail.getByText("stderr", { exact: true })).toHaveCount(0);
      await expect(execDetail).toContainText("running 3 tests");
      await expect(execDetail).toContainText("error: test failed, to rerun pass `--lib`");
      await settleTransitions(page);
      await saveAcceptanceScreenshot(page, testInfo, `t032-terminal-error-${scheme}.png`, { fullPage: true });
      expectNoRuntimeErrors(errors);
    });

    test("T-040 三档视口（680×800 / 920×800 / 1280×800）双行步头对齐、大数字换行、极简步紧缩与 <dl> 详情网格", async ({
      page,
    }, testInfo) => {
      const errors = trackPageErrors(page);
      const longModel = "accounts/fireworks/models/deepseek-v3p1-very-long-snapshot-identifier-20261206";
      const now = Date.now();
      const responsiveHistory: ChatMessageDto[] = [
        {
          id: "m-r-u1",
          role: "user",
          content: "对比长模型名、超大 Token 与极简步在多视口下的对齐效果",
          createdAtMs: now - 6_000,
        },
        {
          id: "m-r-a1",
          role: "assistant",
          content: "三档视口下双行步头、微分组与 `<dl>` 详情网格核对完毕。",
          createdAtMs: now - 1_000,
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
                  toolName: "read",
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
                  toolName: "find",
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
            approvalMode: "auto_edit",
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

      const transcript = getTranscript(page);
      const summaryBtn = transcript.getByRole("button", {
        name: /^已完成 3 步 6\.7s 3\.7k tok\/s ↑\s*130k ↓\s*14\.6k 缓存 75%$/,
      });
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
      await expect(step0.locator(":scope > button")).toHaveAttribute("aria-expanded", "true");
      await step0.getByRole("button", { name: /推理 先汇总超长模型名/ }).click();
      await expect(step0.locator('dl[data-usage-section="tokens"]')).toBeVisible();
      await expect(step1.locator("[data-step-metrics]")).toBeVisible();
      await expect(step2.locator("[data-step-metrics]")).toHaveCount(0);

      for (const vp of [
        { width: 680, height: 800 },
        { width: 920, height: 800 },
        { width: 1280, height: 800 },
      ]) {
        await page.setViewportSize(vp);
        await settleTransitions(page);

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
      await sendChatMessage(page, "检查超长路径文件");
      const longPath =
        "crates/storage-sqlite/src/very_long_unspaced_session_projection_repository_implementation.rs";
      await emitMockEvent(page, "run-vp-narrow-live", {
        sessionId: "sess-t040-vp",
        runId: "run-vp-narrow-live",
        seq: 10,
        type: "tool_call_started",
        stepIndex: 0,
        toolUseId: "tu-vp-long-path",
        toolName: "read",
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
      await settleTransitions(page);
      await saveAcceptanceScreenshot(page, testInfo, `t040-narrow-streaming-${scheme}.png`, { fullPage: true });
      await finishMockRun(page, "run-vp-narrow-live", "completed");
      expectNoRuntimeErrors(errors);
    });

    test("T-052 双模式展示：运行态过程叙事流、跨步探索收缩、超长前序折叠、克制视图切换与终态全步展开", async ({
      page,
    }, testInfo) => {
      const errors = trackPageErrors(page);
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

      await sendChatMessage(page, "修复时间轴展开体验并运行测试");
      const transcript = getTranscript(page);

      const base = { sessionId: "sess-t052", runId: "run-t052" };
      await emitMockEvent(page, "run-t052", { ...base, seq: 10, type: "step_started", stepIndex: 0, model: "claude-sonnet-4-5" });
      await emitMockEvent(page, "run-t052", { ...base, seq: 11, type: "thinking_delta", stepIndex: 0, blockIndex: 0, delta: "先确认时间轴模块分布" });
      await emitMockEvent(page, "run-t052", { ...base, seq: 12, type: "text_delta", stepIndex: 0, blockIndex: 1, delta: "我先检查时间轴与步骤折叠逻辑，定位问题所在。" });
      await emitMockEvent(page, "run-t052", { ...base, seq: 13, type: "tool_call_started", stepIndex: 0, toolUseId: "tu-list", toolName: "find", arguments: { path: "src/features/chat" } });
      await emitMockEvent(page, "run-t052", { ...base, seq: 14, type: "tool_call_finished", stepIndex: 0, toolUseId: "tu-list", toolName: "find", output: { content: [{ type: "text", text: "StepTimeline.tsx\nStepGroup.tsx" }], isError: false }, durationMs: 8 });
      await emitMockEvent(page, "run-t052", { ...base, seq: 15, type: "tool_call_started", stepIndex: 0, toolUseId: "tu-r1", toolName: "read", arguments: { path: "src/features/chat/StepTimeline.tsx" } });
      await emitMockEvent(page, "run-t052", { ...base, seq: 16, type: "tool_call_finished", stepIndex: 0, toolUseId: "tu-r1", toolName: "read", output: { content: [{ type: "text", text: "1| export function StepTimeline()" }], isError: false }, durationMs: 14 });
      await emitMockEvent(page, "run-t052", { ...base, seq: 17, type: "step_finished", stepIndex: 0, durationMs: 900, firstTokenMs: 280, modelDurationMs: 820, usage: { inputTokens: 1200, outputTokens: 160 }, stopReason: { kind: "tool_use" }, model: "claude-sonnet-4-5" });

      await emitMockEvent(page, "run-t052", { ...base, seq: 18, type: "step_started", stepIndex: 1, model: "claude-sonnet-4-5" });
      await emitMockEvent(page, "run-t052", { ...base, seq: 19, type: "thinking_delta", stepIndex: 1, blockIndex: 0, delta: "核对 StepGroup 默认展开条件" });
      await emitMockEvent(page, "run-t052", { ...base, seq: 20, type: "tool_call_started", stepIndex: 1, toolUseId: "tu-r2", toolName: "read", arguments: { path: "src/features/chat/StepGroup.tsx" } });
      await emitMockEvent(page, "run-t052", { ...base, seq: 21, type: "tool_call_finished", stepIndex: 1, toolUseId: "tu-r2", toolName: "read", output: { content: [{ type: "text", text: "1| export function StepGroup()" }], isError: false }, durationMs: 12 });
      await emitMockEvent(page, "run-t052", { ...base, seq: 22, type: "step_finished", stepIndex: 1, durationMs: 700, firstTokenMs: 240, modelDurationMs: 650, usage: { inputTokens: 1600, outputTokens: 120 }, stopReason: { kind: "tool_use" }, model: "claude-sonnet-4-5" });

      await emitMockEvent(page, "run-t052", { ...base, seq: 23, type: "step_started", stepIndex: 2, model: "claude-sonnet-4-5" });
      await emitMockEvent(page, "run-t052", { ...base, seq: 24, type: "text_delta", stepIndex: 2, blockIndex: 0, delta: "定位到 `computeStepAutoOpen` 折叠了多步完成态，现在修改并验证测试。" });
      await emitMockEvent(page, "run-t052", {
        ...base,
        seq: 25,
        type: "tool_call_started",
        stepIndex: 2,
        toolUseId: "tu-edit-1",
        toolName: "edit",
        arguments: {
          path: "src/features/chat/StepGroup.tsx",
          edits: [
            {
              old: "if (totalSteps === 1) return true;\nreturn step.status === 'failed';",
              new: "return true;",
            },
          ],
        },
      });
      await emitMockEvent(page, "run-t052", { ...base, seq: 26, type: "tool_call_finished", stepIndex: 2, toolUseId: "tu-edit-1", toolName: "edit", output: { content: [{ type: "text", text: "已替换 1 处" }], isError: false }, durationMs: 6 });
      await emitMockEvent(page, "run-t052", { ...base, seq: 27, type: "tool_call_started", stepIndex: 2, toolUseId: "tu-test-1", toolName: "exec", arguments: { command: "bun run test -- StepTimeline" } });
      await emitMockEvent(page, "run-t052", { ...base, seq: 28, type: "tool_call_finished", stepIndex: 2, toolUseId: "tu-test-1", toolName: "exec", output: { content: [{ type: "text", text: "exit 1\nFAIL StepTimeline > old assertion\n" }], isError: true }, durationMs: 840 });
      await emitMockEvent(page, "run-t052", { ...base, seq: 29, type: "step_finished", stepIndex: 2, durationMs: 1200, firstTokenMs: 310, modelDurationMs: 350, usage: { inputTokens: 2100, outputTokens: 210 }, stopReason: { kind: "tool_use" }, model: "claude-sonnet-4-5" });

      await emitMockEvent(page, "run-t052", { ...base, seq: 30, type: "step_started", stepIndex: 3, model: "claude-sonnet-4-5" });
      await emitMockEvent(page, "run-t052", { ...base, seq: 31, type: "text_delta", stepIndex: 3, blockIndex: 0, delta: "同步更新 1 条旧测试断言后再验证。" });
      await emitMockEvent(page, "run-t052", { ...base, seq: 32, type: "tool_call_started", stepIndex: 3, toolUseId: "tu-test-2", toolName: "exec", arguments: { command: "bun run test" } });
      await emitMockEvent(page, "run-t052", { ...base, seq: 33, type: "tool_output_delta", stepIndex: 3, toolUseId: "tu-test-2", channel: "stdout", text: "✓ StepTimeline (43 tests)\n✓ process-projection (6 tests)\n" });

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
      const toggleBtn = timeline.locator("[data-timeline-view-toggle]");
      await expect(toggleBtn).toBeVisible();
      const toggleStyle = await toggleBtn.evaluate((el) => {
        const s = window.getComputedStyle(el);
        return { border: s.borderTopWidth, shadow: s.boxShadow };
      });
      expect(toggleStyle).toEqual({ border: "0px", shadow: "none" });
      await settleTransitions(page);
      await assertChatLayoutInvariants(page);
      await saveAcceptanceScreenshot(page, testInfo, `t052-live-process-${scheme}.png`, { fullPage: true });

      await emitMockEvent(page, "run-t052", { ...base, seq: 34, type: "tool_call_finished", stepIndex: 3, toolUseId: "tu-test-2", toolName: "exec", output: { content: [{ type: "text", text: "exit 0\nall passed\n" }], isError: false }, durationMs: 600 });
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
      await settleTransitions(page);
      await saveAcceptanceScreenshot(page, testInfo, `t052-long-run-folded-${scheme}.png`, { fullPage: true });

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
      await settleTransitions(page);
      await saveAcceptanceScreenshot(page, testInfo, `t052-completed-all-open-${scheme}.png`, { fullPage: true });
      expectNoRuntimeErrors(errors);
    });

    test("T-131 工具图片引用：LocalFile 元信息卡与 Attachment 预览/缺失降级态", async ({ page }, testInfo) => {
      const errors = trackPageErrors(page);
      const now = Date.now();
      const pngDataUrl =
        "data:image/png;base64,iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR42mNk+M9QDwADhgGAWjR9awAAAABJRU5ErkJggg==";
      await installTauriMock(page, {
        platform: "windows",
        apiKeyConfigured: true,
        initialSessions: [
          {
            id: "sess-t131",
            title: "工具读图引用校验",
            model: "claude-sonnet-4-5",
            approvalMode: "auto_edit",
            createdAtMs: now - 5_000,
            updatedAtMs: now,
            isActive: false,
          },
        ],
        initialAttachmentData: {
          "tool-att-ok": { status: "active", dataUrl: pngDataUrl },
        },
        initialMessages: {
          "sess-t131": [
            { id: "u1", role: "user", content: "检查三张工具图片状态", createdAtMs: now - 4_000 },
            {
              id: "a1",
              role: "assistant",
              content: "已检查工作区图、活跃工具图与被清理工具图。",
              createdAtMs: now - 3_000,
              status: "completed",
              usage: { inputTokens: 300, outputTokens: 80 },
              steps: [
                {
                  id: "run-img:step:0",
                  stepIndex: 0,
                  model: "claude-sonnet-4-5",
                  durationMs: 600,
                  stopReason: { kind: "end_turn" },
                  usage: { inputTokens: 300, outputTokens: 80 },
                  toolCalls: [
                    {
                      toolUseId: "tu-local",
                      toolName: "read",
                      arguments: { path: "assets/arch.png" },
                      output: {
                        isError: false,
                        content: [
                          { type: "text", text: "[image assets/arch.png 800x600 2048B]" },
                          {
                            type: "image_ref",
                            imageRef: {
                              kind: "local_file",
                              displayPath: "assets/arch.png",
                              mediaType: "image/png",
                              width: 800,
                              height: 600,
                              byteSize: 2048,
                            },
                          },
                        ],
                      },
                      durationMs: 8,
                      status: "completed",
                    },
                    {
                      toolUseId: "tu-att-ok",
                      toolName: "read",
                      arguments: { path: "shot-ok.png" },
                      output: {
                        isError: false,
                        content: [
                          {
                            type: "image_ref",
                            imageRef: {
                              kind: "attachment",
                              attachmentId: "tool-att-ok",
                              mediaType: "image/png",
                              width: 640,
                              height: 480,
                              byteSize: 4096,
                              sourceLabel: "shot-ok.png",
                            },
                          },
                        ],
                      },
                      durationMs: 12,
                      status: "completed",
                    },
                    {
                      toolUseId: "tu-att-missing",
                      toolName: "read",
                      arguments: { path: "shot-gone.png" },
                      output: {
                        isError: false,
                        content: [
                          {
                            type: "image_ref",
                            imageRef: {
                              kind: "attachment",
                              attachmentId: "tool-att-gone",
                              mediaType: "image/png",
                              width: 320,
                              height: 240,
                              byteSize: 1024,
                              sourceLabel: "shot-gone.png",
                            },
                          },
                        ],
                      },
                      durationMs: 10,
                      status: "completed",
                    },
                  ],
                  status: "completed",
                },
              ],
            },
          ],
        },
      });
      await page.goto("/");

      const transcript = getTranscript(page);
      await transcript.getByRole("button", { name: /^已完成 1 步/ }).click();
      const list = transcript.getByRole("list", { name: "执行步骤" });
      await list.getByRole("button", { name: /读取 assets\/arch\.png/ }).click();
      await list.getByRole("button", { name: /读取 shot-ok\.png/ }).click();
      await list.getByRole("button", { name: /读取 shot-gone\.png/ }).click();

      const localDetail = page.getByRole("region", { name: "读取 assets/arch.png 的详情" });
      await expect(localDetail).toContainText("image/png · 800 × 600 · 2 KB");
      await expect(localDetail).toContainText("工作区本地原图");
      await expect(localDetail.locator("img")).toHaveCount(0);

      const okDetail = page.getByRole("region", { name: "读取 shot-ok.png 的详情" });
      await expect(okDetail.getByRole("img", { name: "shot-ok.png" })).toBeVisible();

      const missingDetail = page.getByRole("region", { name: "读取 shot-gone.png 的详情" });
      await expect(missingDetail).toContainText("本地图片已清理或缺失");
      await expect(missingDetail.locator("img")).toHaveCount(0);

      await settleTransitions(page);
      await assertChatLayoutInvariants(page);
      await saveAcceptanceScreenshot(page, testInfo, `t131-tool-image-refs-${scheme}.png`, {
        fullPage: true,
      });
      expectNoRuntimeErrors(errors);
    });
  });
}
