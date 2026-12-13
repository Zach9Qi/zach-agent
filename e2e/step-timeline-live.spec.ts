import { expect, test } from "@playwright/test";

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

// 聚焦真实浏览器内的流式内嵌终端限高滚动物理与实时状态视觉锚点；
// 64 KiB 截断与 <dl> 指标格式化已由 Vitest 单测覆盖，超长模型截断几何见 e2e/step-timeline.spec.ts。
for (const scheme of DUAL_SCHEMES) {
  test.describe(`步骤时间轴实时流与内嵌终端滚动（${scheme}）`, () => {
    test.use({ colorScheme: scheme });

    if (shouldRunFunctionalScheme(scheme)) {
      test("内嵌终端实时流式限高滚动、命令栏固定几何与中止中性视觉", async ({ page }, testInfo) => {
        const errors = trackPageErrors(page);
        const streamLines = Array.from(
          { length: 120 },
          (_, i) => `compiling module-${String(i).padStart(3, "0")} ... ok\n`,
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
                  delayMs: 80,
                  event: {
                    type: "tool_output_delta",
                    stepIndex: 0,
                    toolUseId: "tu-stream-stop",
                    channel: "stdout",
                    text: streamLines,
                  },
                },
                {
                  delayMs: 80,
                  event: {
                    type: "tool_output_delta",
                    stepIndex: 0,
                    toolUseId: "tu-stream-stop",
                    channel: "stdout",
                    text: "running integration suite...\n",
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

        const execRow = transcript.getByRole("button", {
          name: /^运行 cargo test --workspace · crates\/agent-core/,
        });
        await expect(execRow).toHaveAttribute("aria-expanded", "true");
        const execDetail = page.getByRole("region", {
          name: "运行 cargo test --workspace · crates/agent-core 的详情",
        });
        await expect(execDetail).toBeVisible();
        await expect(execDetail.locator("[data-live-output]")).toContainText("running integration suite...");

        // 单层发丝边框内嵌终端面：顶部命令栏固定不动，仅下方输出视口独立限高滚动并自动跟随底部。
        await expect(execDetail).toHaveAttribute("data-inline-terminal");
        const detailFrame = await execDetail.evaluate((el) => {
          const style = window.getComputedStyle(el);
          return { border: style.borderTopWidth, shadow: style.boxShadow };
        });
        expect(detailFrame).toEqual({ border: "1px", shadow: "none" });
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

        // 向上滚动输出区时，命令栏垂直位置保持固定不变，随后恢复贴底以便视觉锚点截图。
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

        // 中途点停止：保留已收到的实时文本，且工具行与时间轴保持中性次级色（非危险红）。
        await page.getByRole("button", { name: "停止生成" }).click();
        await expect(transcript.getByText("已停止生成")).toBeVisible();
        await expect(execRow.locator("svg").first()).toHaveCSS("color", secondaryColor);
        await expect(execRow.locator("svg").first()).not.toHaveCSS("color", dangerColor);
        const toolStatus = execRow.locator("[data-tool-status]");
        await expect(toolStatus).toHaveText("已中止");
        await expect(toolStatus).toHaveCSS("color", secondaryColor);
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
    }
  });
}
