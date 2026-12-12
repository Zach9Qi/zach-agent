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
import { installTauriMock } from "./tauri-mock";

// 从 e2e/step-timeline.spec.ts 拆分：聚焦真实浏览器内的内嵌终端限高滚动与长模型名截断几何（纯状态机/秒表逻辑归口单测）。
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
        await expect(execDetail.locator("[data-inline-terminal-prompt]")).toHaveText("➜ crates/agent-core");
        await expect(execDetail.locator("[data-inline-terminal-prompt]")).toHaveAttribute(
          "title",
          /crates\\agent-core$/,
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

      test("T-038 超长模型名截断不挤压指标与步头几何不变量", async ({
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

        await settleTransitions(page);
        await saveAcceptanceScreenshot(page, testInfo, `t038-metrics-${scheme}.png`, { fullPage: true });
        expectNoRuntimeErrors(errors);
      });
    }
  });
}
