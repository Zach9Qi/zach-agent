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
import { DUAL_SCHEMES, saveAcceptanceScreenshot, shouldRunFunctionalScheme } from "./screenshot";
import { emitMockEvent, finishMockRun, installTauriMock } from "./tauri-mock";

// 从 e2e/step-timeline.spec.ts 拆分：覆盖真实浏览器内的终端实时截断滚动、折叠穿透聚焦、
// 长模型名截断几何与实时秒表审批暂停/恢复。
for (const scheme of DUAL_SCHEMES) {
  test.describe(`步骤时间轴实时流与指标交互（${scheme}）`, () => {
    test.use({ colorScheme: scheme });

    if (shouldRunFunctionalScheme(scheme)) {
      test("终端实时输出超 64 KiB 截断提示与中途停止：保留已收到文本且工具行为中性", async ({
        page,
      }, testInfo) => {
        const errors = trackPageErrors(page);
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
                    toolName: "exec",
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

        const secondaryColor = await resolveCssTokenColor(page, "--fg-secondary", "color");
        const dangerColor = await resolveCssTokenColor(page, "--danger", "color");

        await sendChatMessage(page, "跑全量工作区测试");

        const transcript = getTranscript(page);
        const capsule = transcript.getByRole("button", { name: /正在运行 cargo test --workspace/ });
        await expect(capsule).toBeVisible();
        await expect(capsule).toHaveAttribute("aria-expanded", "true");

        const execRow = transcript.getByRole("button", { name: /^运行 cargo test --workspace · crates\/agent-core/ });
        await expect(execRow).toHaveAttribute("aria-expanded", "true");
        const execDetail = page.getByRole("region", {
          name: "运行 cargo test --workspace · crates/agent-core 的详情",
        });
        await expect(execDetail).toBeVisible();
        await expect(execDetail.locator("[data-live-truncated]")).toHaveText("仅显示最近 64 KiB 输出");
        await expect(execDetail.locator("[data-live-truncated]")).toHaveCSS("color", secondaryColor);
        await expect(execDetail.locator("[data-live-output]")).toContainText("running integration suite...");
        await expect(execDetail.locator("[data-live-output]")).not.toContainText("module-0000");

        // 单层发丝边框内嵌终端面：顶部命令栏固定不动，仅下方输出视口独立限高滚动并自动跟随底部。
        await expect(execDetail).toHaveAttribute("data-inline-terminal");
        const detailFrame = await execDetail.evaluate((el) => {
          const style = window.getComputedStyle(el);
          return { border: style.borderTopWidth, shadow: style.boxShadow };
        });
        expect(detailFrame).toEqual({ border: "1px", shadow: "none" });
        await expect(execDetail.locator("[data-inline-terminal-prompt]")).toHaveText(
          /PS .*crates\\agent-core>/,
        );
        await expect(execDetail.locator("code", { hasText: "cargo test --workspace" })).toBeVisible();
        await expect(execDetail.getByRole("button", { name: "复制命令" })).toBeVisible();
        await expect(execDetail.locator("[data-inline-terminal-cursor]")).toBeVisible();
        const liveMetrics = await execDetail.evaluate((el) => {
          const cmd = el.querySelector("[data-inline-terminal-command]");
          const vp = el.querySelector("[data-inline-terminal-viewport]");
          if (!cmd || !vp) return null;
          const elRect = el.getBoundingClientRect();
          const cmdRect = cmd.getBoundingClientRect();
          const vpRect = vp.getBoundingClientRect();
          return {
            cmdInsideViewport: vp.contains(cmd),
            cmdTopOffset: cmdRect.top - elRect.top,
            vpStartsBelowCmd: vpRect.top >= cmdRect.bottom - 1,
            scrollTop: vp.scrollTop,
            scrollHeight: vp.scrollHeight,
            clientHeight: vp.clientHeight,
          };
        });
        expect(liveMetrics).not.toBeNull();
        expect(liveMetrics?.cmdInsideViewport).toBe(false);
        expect(liveMetrics?.cmdTopOffset).toBeLessThanOrEqual(2);
        expect(liveMetrics?.vpStartsBelowCmd).toBe(true);
        expect(liveMetrics?.scrollHeight ?? 0).toBeGreaterThan(liveMetrics?.clientHeight ?? 0);
        expect(liveMetrics?.scrollTop ?? 0).toBeGreaterThan(0);

        // 向上滚动输出区时，命令栏垂直位置保持固定不变，随后恢复贴底以便后续验收截图。
        const cmdTopBeforeScroll = (
          await execDetail.locator("[data-inline-terminal-command]").boundingBox()
        )?.y;
        await execDetail.locator("[data-inline-terminal-viewport]").evaluate((el) => {
          el.scrollTop = 0;
        });
        const cmdTopAfterScroll = (
          await execDetail.locator("[data-inline-terminal-command]").boundingBox()
        )?.y;
        expect(cmdTopBeforeScroll).toBeDefined();
        expect(Math.abs((cmdTopAfterScroll ?? 0) - (cmdTopBeforeScroll ?? 0))).toBeLessThanOrEqual(1);
        await execDetail.locator("[data-inline-terminal-viewport]").evaluate((el) => {
          el.scrollTop = el.scrollHeight;
        });

        await settleTransitions(page);
        await saveAcceptanceScreenshot(page, testInfo, `t034-terminal-live-${scheme}.png`);

        // 中途点停止：仍可见已收到的实时文本，且工具行与说明保持中性次级色（非危险红）。
        await page.getByRole("button", { name: "停止生成" }).click();
        await expect(transcript.getByText("已停止生成")).toBeVisible();
        await expect(transcript.getByRole("button", { name: /^已停止 1 步/ })).toBeVisible();
        await expect(execRow.locator("svg").first()).toHaveCSS("color", secondaryColor);
        await expect(execRow.locator("svg").first()).not.toHaveCSS("color", dangerColor);
        const toolStatus = execRow.locator("[data-tool-status]");
        await expect(toolStatus).toHaveText("已中止");
        await expect(toolStatus).toHaveCSS("color", secondaryColor);
        await expect(transcript.locator('[data-timeline-row="tool"] > p')).toHaveCount(0);
        await expect(execDetail.getByText("已中止")).toHaveCount(0);
        const dangerNodesInTimeline = await transcript.evaluate(
          (root, dangerRgb) =>
            Array.from(root.querySelectorAll("[data-step-timeline] *")).filter(
              (node) => window.getComputedStyle(node).color === dangerRgb,
            ).length,
          dangerColor,
        );
        expect(dangerNodesInTimeline).toBe(0);
        await expect(execDetail.locator("[data-live-output]")).toContainText("running integration suite...");
        expectNoRuntimeErrors(errors);
      });

      test("T-036 按步聚合时间轴：流中按步展开、审批卡折叠穿透聚焦拒绝、完成后自动收折与收尾正文去重", async ({
        page,
      }, testInfo) => {
        const errors = trackPageErrors(page);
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

        await sendChatMessage(page, "检查配置并运行测试");
        const transcript = getTranscript(page);

        // Step 0：中间正文 + read。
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
          toolName: "read",
          arguments: { path: "Cargo.toml" },
        });
        await emitMockEvent(page, "run-t036", {
          sessionId: "sess-t036",
          runId: "run-t036",
          seq: 12,
          type: "tool_call_finished",
          stepIndex: 0,
          toolUseId: "tu-read-cfg",
          toolName: "read",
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
          toolName: "exec",
          arguments: { command: "cargo test -p agent-core" },
        });
        await emitMockEvent(page, "run-t036", {
          sessionId: "sess-t036",
          runId: "run-t036",
          seq: 17,
          type: "approval_requested",
          stepIndex: 1,
          toolUseId: "tu-exec-test",
          toolName: "exec",
          arguments: { command: "cargo test -p agent-core" },
          reason: "执行终端测试命令需要确认",
          rememberOptions: [],
        });

        const approvalCard = transcript.locator('[data-step-timeline] [data-approval-card="tu-exec-test"]');
        await expect(approvalCard).toBeVisible();
        await expect(approvalCard.getByRole("button", { name: "拒绝" })).toBeFocused();
        await expect(transcript.getByRole("button", { name: /^运行 cargo test -p agent-core/ })).toHaveAttribute(
          "aria-expanded",
          "false",
        );
        const pausedCapsule = transcript.getByRole("button", { name: /^等待审批/ });
        await expect(pausedCapsule).toHaveAttribute("aria-expanded", "true");
        await expect(pausedCapsule).toHaveAttribute("aria-disabled", "true");
        await expect(pausedCapsule).toHaveCSS("cursor", "default");
        await pausedCapsule.click({ force: true });
        await expect(pausedCapsule).toHaveAttribute("aria-expanded", "true");
        await expect(approvalCard).toBeVisible();
        await settleTransitions(page);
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
          toolName: "exec",
          output: { content: [{ type: "text", text: "exit 0\nok 42 passed\n" }], isError: false },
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
        await settleTransitions(page);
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

        const doneCapsule = transcript.getByRole("button", { name: /^已完成 3 步/ });
        await expect(doneCapsule).toHaveAttribute("aria-expanded", "true");
        await expect(transcript.getByText("核验完成，配置与 42 项测试均通过。")).toHaveCount(1);
        const stepFrame = await transcript
          .locator('[data-timeline-step="run-t036:step:0"]')
          .evaluate((el) => {
            const style = window.getComputedStyle(el);
            return { border: style.borderTopWidth, shadow: style.boxShadow };
          });
        expect(stepFrame).toEqual({ border: "0px", shadow: "none" });
        await expect(transcript.getByRole("button", { name: /^第 1 步/ })).toHaveAttribute("aria-expanded", "true");
        await expect(transcript.getByRole("button", { name: /^第 3 步/ })).toHaveAttribute("aria-expanded", "true");
        await settleTransitions(page);
        await saveAcceptanceScreenshot(page, testInfo, `t036-completed-expanded-${scheme}.png`, { fullPage: true });
        expectNoRuntimeErrors(errors);
      });

      test("T-038 超长模型名截断不挤压指标、单帧速率回落与 model_finished 审批前实时刷新", async ({
        page,
      }, testInfo) => {
        const errors = trackPageErrors(page);
        const longModel = "accounts/fireworks/models/deepseek-v3p1-very-long-snapshot-identifier-20261206";
        const now = Date.now();
        const metricsHistory: ChatMessageDto[] = [
          { id: "m-u1", role: "user", content: "对比两步模型指标与长模型名截断", createdAtMs: now - 5_000 },
          {
            id: "m-a1",
            role: "assistant",
            content: "两步均已核对完毕。",
            createdAtMs: now - 1_000,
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
                    toolName: "read",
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
              approvalMode: "auto_edit",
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

        const transcript = getTranscript(page);
        const summaryBtn = transcript.getByRole("button", {
          name: /^已完成 2 步 2\.6s 147 tok\/s ↑\s*3\.0k ↓\s*220 缓存 52%$/,
        });
        await expect(summaryBtn).toBeVisible();
        await summaryBtn.click();

        const list = transcript.getByRole("list", { name: "执行步骤" }).first();
        const step1 = list.locator('[data-timeline-step="run-m:step:0"]');
        const step1Btn = step1.locator(":scope > button");
        await expect(step1Btn.locator("[data-step-model]")).toHaveText(longModel);
        await expect(step1Btn.locator("[data-step-model]")).toHaveAttribute("title", longModel);
        await expect(step1Btn.locator("[data-step-duration]")).toHaveText("2.1s");
        await expect(step1Btn.locator("[data-step-metrics]")).toHaveText("首字 380ms 200 tok/s ↑1.2k ↓200 缓存 52%");

        const step2 = list.locator('[data-timeline-step="run-m:step:1"]');
        await expect(step2.locator("[data-step-model]")).toHaveText("claude-sonnet-4-5-20250929");
        await expect(step2.locator("[data-step-duration]")).toHaveText("520ms");
        await expect(step2.locator("[data-step-metrics]")).toHaveText("首字 500ms 40.0 tok/s ↑1.8k ↓20");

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

        await sendChatMessage(page, "运行一次需要审批的检查");

        const liveTimeline = transcript.locator('[data-step-timeline][data-timeline-view="process"]');
        await liveTimeline.getByRole("button", { name: "切换为按步查看" }).click();
        const liveStep = transcript.locator('[data-timeline-step="run-t038-live:step:0"]');
        await expect(liveStep.locator("[data-step-model]")).toHaveText("claude-sonnet-4-5");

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
          toolName: "exec",
          arguments: { command: "cargo test -p agent-core" },
        });
        await emitMockEvent(page, "run-t038-live", {
          sessionId: "sess-t038",
          runId: "run-t038-live",
          seq: 12,
          type: "approval_requested",
          stepIndex: 0,
          toolUseId: "tu-t038-exec",
          toolName: "exec",
          arguments: { command: "cargo test -p agent-core" },
          reason: "执行测试命令需要审批确认",
          rememberOptions: [],
        });

        await expect(liveStep.locator("[data-step-model]")).toHaveText("claude-sonnet-4-5-20250929");
        await expect(liveStep.locator("[data-step-duration]")).toHaveText(/^\d+\.\ds$/);
        await expect(liveStep.locator("[data-step-metrics]")).toHaveText(
          "首字 420ms 100 tok/s ↑1.2k ↓100",
        );
        await expect(liveStep.locator('[data-approval-card="tu-t038-exec"]')).toBeVisible();

        await settleTransitions(page);
        await saveAcceptanceScreenshot(page, testInfo, `t038-metrics-${scheme}.png`, { fullPage: true });
        expectNoRuntimeErrors(errors);
      });

      test("T-040 实时动态计时、Anthropic 流首无 ↓0 与多步 stepIndex=1 审批暂停/恢复", async ({
        page,
      }, testInfo) => {
        const errors = trackPageErrors(page);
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

        const warningColor = await resolveCssTokenColor(page, "--warning", "color");

        await sendChatMessage(page, "排查全链路实时指标与多步审批");

        const transcript = getTranscript(page);
        const status = transcript.locator('[data-step-timeline] > [data-timeline-header] > [role="status"]');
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
        await expect(status.locator('[data-rate-scope="turn"]')).toHaveCount(0);
        await expect(status.locator('[data-cache-scope="turn"]')).toHaveCount(0);
        await expect(step0.locator('[data-token-scope="step"]')).toHaveText("↑1.5k");
        await expect(step0.locator('[data-token-direction="output"]')).toHaveCount(0);
        await settleTransitions(page);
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
          toolName: "read",
          arguments: { path: "Cargo.toml" },
        });
        await emitMockEvent(page, "run-t040-live", {
          sessionId: "sess-t040-live",
          runId: "run-t040-live",
          seq: 15,
          type: "tool_call_finished",
          stepIndex: 1,
          toolUseId: "tu-step1-read",
          toolName: "read",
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
          toolName: "exec",
          arguments: { command: "cargo test -p agent-core" },
        });

        const step1 = transcript.locator('[data-timeline-step="run-t040-live:step:1"]');
        const step1ExecRow = step1.getByRole("button", { name: /^运行 cargo test -p agent-core/ });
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
          toolName: "exec",
          arguments: { command: "cargo test -p agent-core" },
          reason: "执行测试命令需确认",
          rememberOptions: [
            {
              optionId: "cmd_prefix:cargo_test",
              label: "总是允许 `cargo test` 命令",
              payload: { kind: "command_prefix", shell: "gitBash", prefix: ["cargo", "test"] },
            },
          ],
        });

        // 挂起期间：仅顶部汇总条显示唯一中性“等待审批”；步 1 右侧与待审工具行显示静态冻结耗时，
        // 先前已完成的 read 保留 120ms，且总耗时冻结不动、审批卡外无警告色。
        await expect(status).toContainText("等待审批");
        await expect(step1.locator("[data-step-duration]")).toHaveText(/^\d+\.\ds$/);
        await expect(step1ExecRow).toHaveAttribute("aria-expanded", "false");
        const step1ToolMetrics = step1.locator('[data-timeline-row="tool"] [data-row-metric]');
        await expect(step1ToolMetrics.nth(0)).toHaveText("120ms");
        await expect(step1ToolMetrics.nth(1)).toHaveText(/^\d+\.\ds$/);
        const warningsOutsideApprovalCard = await transcript.evaluate(
          (root, warnRgb) =>
            Array.from(root.querySelectorAll("*")).filter(
              (node) =>
                node.closest(
                  "[data-approval-card], [data-inline-terminal] [data-cmd-token], [data-inline-terminal] [data-ansi-styled]",
                ) === null && window.getComputedStyle(node).color === warnRgb,
            ).length,
          warningColor,
        );
        expect(warningsOutsideApprovalCard).toBe(0);

        const pausedSummaryDuration = (await status.locator("[data-summary-duration]").textContent()) ?? "";
        await page.waitForTimeout(500);
        await expect(status.locator("[data-summary-duration]")).toHaveText(pausedSummaryDuration);
        await settleTransitions(page);
        await saveAcceptanceScreenshot(page, testInfo, `t040-approval-paused-${scheme}.png`, { fullPage: true });

        // 批准第 2 步审批（未绑工作区时本工作区持久允许禁用，点击本会话允许）：审批卡退场，步 1 秒表从暂停值连续续跑，且终端行自动展开。
        const step1Card = step1.locator('[data-approval-card="tu-step1-exec"]');
        await expect(step1Card.getByRole("button", { name: "拒绝" })).toBeFocused();
        await expect(step1Card.getByRole("button", { name: "本会话允许" })).toBeEnabled();
        await expect(step1Card.getByRole("button", { name: "本工作区持久允许" })).toBeDisabled();
        await step1Card.getByRole("button", { name: "本会话允许" }).click();
        await expect(step1Card).toHaveCount(0);
        await expect(status).toContainText("正在运行 cargo test -p agent-core");
        await expect(step1ExecRow).toHaveAttribute("aria-expanded", "true");
        const resumedStepDuration = await step1.locator("[data-step-duration]").textContent();
        const resumedSeconds = Number(/(\d+\.\d)s/.exec(resumedStepDuration ?? "")?.[1] ?? "0");
        expect(resumedSeconds).toBeGreaterThanOrEqual(0.3);

        await finishMockRun(page, "run-t040-live", "completed");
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
        expectNoRuntimeErrors(errors);
      });
    }
  });
}
