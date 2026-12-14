import { expect, test, type Locator, type Route } from "@playwright/test";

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
import { DUAL_SCHEMES, saveAcceptanceScreenshot, shouldRunFunctionalScheme } from "./screenshot";
import { emitMockEvent, finishMockRun, installTauriMock, readInvokedCommands } from "./tauri-mock";

// T-032/T-038/T-040 步骤时间轴：真实浏览器内的 Diff 容器响应、CSS 色彩、三档视口防重叠与超长模型截断几何；
// 纯 <dl> 文案、tooltip 格式化与 process-projection 状态机已由 Vitest 单测覆盖，实时流式滚动物理见 e2e/step-timeline-live.spec.ts。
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

    test("内置工具：edit 灰阶差异、@container < 640px 响应式切换与 exec 非 0 退出码", async ({ page }, testInfo) => {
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

    if (shouldRunFunctionalScheme(scheme)) {
      test("T-038/T-040 三档视口（680×800 / 920×800 / 1280×800）超长模型截断、双行步头对齐与长路径流式不溢出", async ({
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
        const summaryBtn = transcript.getByRole("button", { name: /^已完成 3 步/ });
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

            const s0Btn = step0El.querySelector(":scope > button");
            const s0Label = step0El.querySelector("[data-step-label]")?.getBoundingClientRect();
            const s0ModelEl = step0El.querySelector("[data-step-model]");
            const s0Model = s0ModelEl?.getBoundingClientRect();
            const s0Dur = step0El.querySelector("[data-step-duration]")?.getBoundingClientRect();
            const s0MetricsEl = step0El.querySelector("[data-step-metrics]");
            const s0Metrics = s0MetricsEl?.getBoundingClientRect();
            const s0FirstGroup = s0MetricsEl?.querySelector("[data-metric-group]")?.getBoundingClientRect();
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
              !s0Btn ||
              !s0Label ||
              !s0ModelEl ||
              !s0Model ||
              !s0Dur ||
              !s0MetricsEl ||
              !s0Metrics ||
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
            const btnStyle = window.getComputedStyle(s0Btn);
            return {
              pageHorizontalOverflow: document.documentElement.scrollWidth > window.innerWidth + 1,
              summaryFitsInsideMain: summaryRect.right <= mainRect.right + 1,
              summarySelfOverflow: summaryHeaderBtn.scrollWidth > summaryHeaderBtn.clientWidth + 1,
              modelWidth: Math.round(s0Model.width),
              modelTruncated: s0ModelEl.scrollWidth > s0ModelEl.clientWidth,
              primaryNonOverlapping: s0Model.right <= s0Dur.left + 1,
              metricsBelowPrimary: s0Metrics.top >= s0Model.bottom - 1,
              metricsOverflow: s0MetricsEl.scrollWidth > s0MetricsEl.clientWidth,
              step0AlignedWithLabel: Math.abs(s0FirstGroup.left - s0Label.left) <= 2,
              step0Step1Aligned: Math.abs(s0FirstGroup.left - s1FirstGroup.left) <= 2,
              minimalStepCompactHeight: s2Btn.height <= 32,
              tokensSectionUnclipped: tokensDl.bottom <= detailSection.bottom + 1,
              allMicroGroupsBorderless: microGroups.every((g) => g.border === "0px" && g.shadow === "none"),
              btnBorder: btnStyle.borderTopWidth,
              btnShadow: btnStyle.boxShadow,
            };
          });

          expect(metrics).not.toBeNull();
          expect(metrics?.pageHorizontalOverflow).toBe(false);
          expect(metrics?.summaryFitsInsideMain).toBe(true);
          expect(metrics?.summarySelfOverflow).toBe(false);
          expect(metrics?.modelWidth).toBeGreaterThanOrEqual(160);
          if (vp.width <= 920) {
            expect(metrics?.modelTruncated).toBe(true);
          }
          expect(metrics?.primaryNonOverlapping).toBe(true);
          expect(metrics?.metricsBelowPrimary).toBe(true);
          expect(metrics?.metricsOverflow).toBe(false);
          expect(metrics?.step0AlignedWithLabel).toBe(true);
          expect(metrics?.step0Step1Aligned).toBe(true);
          expect(metrics?.minimalStepCompactHeight).toBe(true);
          expect(metrics?.tokensSectionUnclipped).toBe(true);
          expect(metrics?.allMicroGroupsBorderless).toBe(true);
          expect(metrics?.btnBorder).toBe("0px");
          expect(metrics?.btnShadow).toBe("none");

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
    }

    test("T-131 / T-141 用户附件与工具图片引用：attachment:// 原图懒加载、共用灯箱与 404 不可用降级态", async ({
      page,
    }, testInfo) => {
      const okSha = "a".repeat(64);
      const missingSha = "b".repeat(64);
      const expectedMissingUrls = new Set([
        `http://attachment.localhost/${missingSha}.png`,
        `attachment://localhost/${missingSha}.png`,
      ]);
      const errors: { pageErrors: string[]; consoleErrors: string[] } = { pageErrors: [], consoleErrors: [] };
      page.on("pageerror", (error) => errors.pageErrors.push(error.message));
      page.on("console", (message) => {
        if (message.type() !== "error") return;
        const url = message.location()?.url ?? "";
        if (expectedMissingUrls.has(url) && message.text().includes("404")) return;
        errors.consoleErrors.push(`${message.text()} (${url})`);
      });

      const pngBytes = Buffer.from(
        "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR42mNk+M9QDwADhgGAWjR9awAAAABJRU5ErkJggg==",
        "base64",
      );
      const routeAttachment = async (route: Route) => {
        const reqUrl = route.request().url();
        if (reqUrl === `http://attachment.localhost/${okSha}.png` || reqUrl === `attachment://localhost/${okSha}.png`) {
          await route.fulfill({ status: 200, contentType: "image/png", body: pngBytes });
          return;
        }
        if (expectedMissingUrls.has(reqUrl)) {
          await route.fulfill({ status: 404, contentType: "text/plain", body: "Not Found" });
          return;
        }
        await route.abort();
      };
      await page.route("http://attachment.localhost/**", routeAttachment);
      await page.route("attachment://localhost/**", routeAttachment);

      const makeReadImageCall = (toolUseId: string, path: string, sha256: string, width: number, height: number, byteSize: number) => ({
        toolUseId,
        toolName: "read" as const,
        arguments: { path },
        output: {
          isError: false,
          content: [
            { type: "text" as const, text: `[image ${path} ${width}x${height} ${byteSize}B]` },
            { type: "image_ref" as const, imageRef: { sha256, mediaType: "image/png", width, height, byteSize } },
          ],
        },
        durationMs: 12,
        status: "completed" as const,
      });
      const expectLightboxFor = async (trigger: Locator, title: string) => {
        await trigger.click();
        const dialog = page.getByRole("dialog");
        await expect(dialog.getByRole("heading", { name: title })).toBeVisible();
        await expect.poll(() => dialog.getByRole("img", { name: title }).evaluate((n) => (n as HTMLImageElement).naturalWidth)).toBe(1);
        await dialog.getByRole("button", { name: "关闭对话框", exact: true }).click();
        await expect(page.getByRole("dialog")).toHaveCount(0);
      };

      const now = Date.now();
      await installTauriMock(page, {
        platform: "windows",
        apiKeyConfigured: true,
        initialSessions: [{
          id: "sess-t131",
          title: "工具读图引用校验",
          model: "claude-sonnet-4-5",
          approvalMode: "auto_edit",
          createdAtMs: now - 5_000,
          updatedAtMs: now,
          isActive: false,
        }],
        initialMessages: {
          "sess-t131": [
            {
              id: "u1",
              role: "user",
              content: "检查用户附件与工具图片状态",
              createdAtMs: now - 4_000,
              attachments: [
                { sha256: okSha, mediaType: "image/png", byteSize: 4096, width: 640, height: 480 },
                { sha256: missingSha, mediaType: "image/png", byteSize: 1024, width: 320, height: 240 },
              ],
            },
            {
              id: "a1",
              role: "assistant",
              content: "已检查活跃工具图与缺失工具图。",
              createdAtMs: now - 3_000,
              status: "completed",
              usage: { inputTokens: 300, outputTokens: 80 },
              steps: [{
                id: "run-img:step:0",
                stepIndex: 0,
                model: "claude-sonnet-4-5",
                durationMs: 600,
                stopReason: { kind: "end_turn" },
                usage: { inputTokens: 300, outputTokens: 80 },
                toolCalls: [
                  makeReadImageCall("tu-att-ok", "assets/shot-ok.png", okSha, 640, 480, 4096),
                  makeReadImageCall("tu-att-missing", "assets/shot-gone.png", missingSha, 320, 240, 1024),
                ],
                status: "completed",
              }],
            },
          ],
        },
      });
      await page.goto("/");

      const transcript = getTranscript(page);
      const userOkBtn = transcript.getByRole("button", { name: "查看图 1" });
      const userOkImg = userOkBtn.getByRole("img", { name: "图 1" });
      await expect(userOkImg).toBeVisible();
      await expect(userOkImg).toHaveAttribute("loading", "lazy");
      await expect.poll(() => userOkImg.evaluate((n) => (n as HTMLImageElement).naturalWidth)).toBe(1);
      await expect(transcript.getByRole("img", { name: "图 2（图片不可用）" })).toContainText("图片不可用");
      await expectLightboxFor(userOkBtn, "图 1");

      await transcript.getByRole("button", { name: /^已完成 1 步/ }).click();
      const list = transcript.getByRole("list", { name: "执行步骤" });
      await list.getByRole("button", { name: /读取 assets\/shot-ok\.png/ }).click();
      await list.getByRole("button", { name: /读取 assets\/shot-gone\.png/ }).click();

      const okDetail = page.getByRole("region", { name: "读取 assets/shot-ok.png 的详情" });
      await expect(okDetail).toContainText("assets/shot-ok.png");
      const okImg = okDetail.getByRole("img", { name: "assets/shot-ok.png" });
      await expect(okImg).toBeVisible();
      await expect(okImg).toHaveAttribute("loading", "lazy");
      await expect.poll(() => okImg.evaluate((n) => (n as HTMLImageElement).naturalWidth)).toBe(1);
      await expectLightboxFor(okDetail.getByRole("button", { name: "查看assets/shot-ok.png" }), "assets/shot-ok.png");

      const missingDetail = page.getByRole("region", { name: "读取 assets/shot-gone.png 的详情" });
      await expect(missingDetail).toContainText("assets/shot-gone.png");
      await expect(missingDetail).toContainText("图片不可用");
      await expect(missingDetail.locator("img")).toHaveCount(0);

      expect(await readInvokedCommands(page)).not.toContain("get_attachment_data");
      await settleTransitions(page);
      await assertChatLayoutInvariants(page);
      await saveAcceptanceScreenshot(page, testInfo, `t131-tool-image-refs-${scheme}.png`, { fullPage: true });
      expectNoRuntimeErrors(errors);
    });
  });
}
