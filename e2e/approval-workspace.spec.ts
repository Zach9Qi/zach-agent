import { expect, test } from "@playwright/test";

import {
  expectNoRuntimeErrors,
  getComposer,
  getTranscript,
  openSettingsTab,
  resolveCssTokenColor,
  sendChatMessage,
  settleTransitions,
  trackPageErrors,
} from "./helpers";
import { assertChatLayoutInvariants, assertNoWorkbenchHorizontalOverflow } from "./layout-invariants";
import { DUAL_SCHEMES, saveAcceptanceScreenshot, shouldRunFunctionalScheme } from "./screenshot";
import { emitMockEvent, installTauriMock, readInvokedCalls } from "./tauri-mock";

for (const scheme of DUAL_SCHEMES) {
  test.describe(`流内审批卡与会话工作区（${scheme}）`, () => {
    test.use({ colorScheme: scheme });

    if (shouldRunFunctionalScheme(scheme)) {
      test("工作区触发器、弹层绑定/解绑与 INVALID_WORKSPACE 就地恢复", async ({ page }, testInfo) => {
        const errors = trackPageErrors(page);
        const now = Date.now();

        await installTauriMock(page, {
          platform: "windows",
          apiKeyConfigured: true,
          dialogPaths: ["C:\\work\\project-recovered"],
          invalidWorkspaces: ["C:\\work\\deleted-dir"],
          initialSessions: [
            {
              id: "sess-ws",
              title: "工作区绑定验证",
              model: "claude-sonnet-4-5",
              workspaceRoot: "C:\\work\\deleted-dir",
              approvalMode: "auto_edit",
              createdAtMs: now - 5_000,
              updatedAtMs: now,
              isActive: false,
            },
            {
              id: "sess-existing",
              title: "既有工作区历史",
              model: "claude-sonnet-4-5",
              workspaceRoot: "C:\\work\\project-existing",
              approvalMode: "auto_edit",
              createdAtMs: now - 10_000,
              updatedAtMs: now - 5_000,
              isActive: false,
            },
          ],
          initialMessages: {
            "sess-ws": [
              { id: "m-1", role: "user", content: "先检查当前目录结构", createdAtMs: now - 2000 },
              {
                id: "m-2",
                role: "assistant",
                content: "已记录当前工作区绑定。",
                createdAtMs: now - 1000,
                status: "completed",
              },
            ],
          },
        });
        await page.goto("/");

        const trigger = page.getByRole("button", { name: "当前工作区：C:\\work\\deleted-dir" });
        await expect(trigger).toBeVisible();
        await trigger.click();

        const popover = page.getByRole("dialog", { name: "会话工作区" });
        await expect(popover).toBeVisible();
        await expect(popover).toContainText("C:\\work\\deleted-dir");
        await expect(popover).toContainText("C:\\work\\project-existing");
        // 严禁手动路径输入框，仅允许选择“不使用工作区”、历史工作区或打开系统文件夹。
        await expect(popover.getByRole("textbox")).toHaveCount(0);
        await expect(popover.getByRole("button", { name: "打开文件夹..." })).toBeVisible();
        await settleTransitions(page);
        await saveAcceptanceScreenshot(page, testInfo, `t028-workspace-popover-${scheme}.png`);

        await page.keyboard.press("Escape");
        await expect(popover).toBeHidden();

        // 已绑目录失效时发送消息返回 INVALID_WORKSPACE，内联出现重选与解除绑定入口。
        const composer = getComposer(page);
        await sendChatMessage(page, "列出仓库文件");

        const alert = page.getByRole("alert");
        await expect(alert).toContainText("工作区路径不可用");
        const reselectBtn = alert.getByRole("button", { name: "重选工作区" });
        const clearBtn = alert.getByRole("button", { name: "解除绑定" });
        await expect(reselectBtn).toBeVisible();
        await expect(clearBtn).toBeVisible();
        await settleTransitions(page);
        await saveAcceptanceScreenshot(page, testInfo, `t023-invalid-workspace-${scheme}.png`);

        // 点击“重选工作区”走 plugin:dialog|open -> set_session_workspace 并自动清除错误条。
        await reselectBtn.click();
        await expect(alert).toBeHidden();
        const recoveredTrigger = page.getByRole("button", {
          name: "当前工作区：C:\\work\\project-recovered",
        });
        await expect(recoveredTrigger).toBeVisible();

        // 从工作区选择器列表中点选既有历史工作区进行切换。
        await recoveredTrigger.click();
        await page
          .getByRole("dialog", { name: "会话工作区" })
          .getByRole("button", { name: /project-existing/ })
          .click();
        await expect(
          page.getByRole("button", { name: "当前工作区：C:\\work\\project-existing" }),
        ).toBeVisible();

        // 选择“不使用工作区”退回纯对话模式并可正常发送。
        await page.getByRole("button", { name: "当前工作区：C:\\work\\project-existing" }).click();
        await page
          .getByRole("dialog", { name: "会话工作区" })
          .getByRole("button", { name: /不使用工作区/ })
          .click();
        await expect(page.getByRole("button", { name: "绑定会话工作区" })).toBeVisible();

        await composer.press("Enter");
        await expect(getTranscript(page)).toContainText("已收到：列出仓库文件");

        const calls = await readInvokedCalls(page);
        expect(calls.some((call) => call.cmd === "plugin:dialog|open")).toBe(true);
        expect(
          calls.filter((call) => call.cmd === "set_session_workspace").map((call) => call.args),
        ).toEqual([
          { input: { sessionId: "sess-ws", workspaceRoot: "C:\\work\\project-recovered" } },
          { input: { sessionId: "sess-ws", workspaceRoot: "C:\\work\\project-existing" } },
          { input: { sessionId: "sess-ws", workspaceRoot: null } },
        ]);
        expectNoRuntimeErrors(errors);
      });
    }

    test("流内审批卡：具象记住双作用域、无记住选项、拒绝反馈、默认焦点与停止中止", async ({ page }, testInfo) => {
      const errors = trackPageErrors(page);
      const now = Date.now();

      await installTauriMock(page, {
        platform: "windows",
        apiKeyConfigured: true,
        initialSessions: [
          {
            id: "sess-app",
            title: "流内审批验证",
            model: "claude-sonnet-4-5",
            workspaceRoot: "C:\\work\\zach-agent",
            approvalMode: "auto_edit",
            createdAtMs: now - 5_000,
            updatedAtMs: now,
            isActive: false,
          },
        ],
        sendPlans: [
          {
            kind: "stream",
            sessionId: "sess-app",
            runId: "run-app",
            chunks: [{ delayMs: 10, thinking: "先检查构建与敏感文件" }],
            holdOpen: true,
          },
        ],
      });
      await page.goto("/");

      const warningColor = await resolveCssTokenColor(page, "--warning", "color");
      const inkBg = await resolveCssTokenColor(page, "--ink", "backgroundColor");

      const composer = getComposer(page);
      await sendChatMessage(page, "运行测试并核对外部配置");

      const transcript = getTranscript(page);
      await expect(transcript.getByRole("status")).toContainText("正在思考");
      // 运行中工作区与权限模式触发器必须禁用。
      await expect(
        page.getByRole("button", { name: "当前工作区：C:\\work\\zach-agent" }),
      ).toBeDisabled();
      await expect(page.getByRole("button", { name: "权限模式：标准协作" })).toBeDisabled();

      // 0) 带 rememberOptions 且已绑定工作区的 find：展示具象规则、双作用域按钮均可用、默认焦点落拒绝。
      await emitMockEvent(page, "run-app", {
        sessionId: "sess-app",
        runId: "run-app",
        seq: 18,
        type: "tool_call_started",
        stepIndex: 0,
        toolUseId: "tu-list",
        toolName: "find",
        arguments: { path: "." },
      });
      await emitMockEvent(page, "run-app", {
        sessionId: "sess-app",
        runId: "run-app",
        seq: 19,
        type: "approval_requested",
        stepIndex: 0,
        toolUseId: "tu-list",
        toolName: "find",
        arguments: { path: "." },
        reason: "",
        rememberOptions: [
          { optionId: "tool:find", label: "列出工作区文件", payload: { kind: "tool", toolName: "find" } },
        ],
      });

      const listCard = transcript.locator('[data-approval-card="tu-list"]');
      await expect(listCard).toBeVisible();
      await expect(listCard).toContainText("请求查找工作区文件");
      await expect(listCard).not.toContainText("普通风险");
      await expect(listCard.locator("p")).toHaveCount(0);
      await expect(listCard).toContainText("C:\\work\\zach-agent");
      await expect(listCard.locator("svg").first()).not.toHaveCSS("color", warningColor);
      await expect(listCard).toContainText("记住授权：列出工作区文件");
      await expect(listCard.getByRole("button", { name: "本会话允许" })).toBeEnabled();
      await expect(listCard.getByRole("button", { name: "本工作区持久允许" })).toBeEnabled();
      await expect(listCard.getByRole("button", { name: "拒绝" })).toBeFocused();
      await expect(composer).toHaveAttribute("placeholder", "请先处理上方审批请求");
      await expect(page.getByRole("button", { name: "停止生成" })).not.toHaveCSS(
        "background-color",
        inkBg,
      );
      await settleTransitions(page);
      await saveAcceptanceScreenshot(page, testInfo, `t051-approval-file-list-${scheme}.png`);

      await listCard.getByRole("button", { name: "仅本次允许" }).click();
      await expect(listCard).toHaveCount(0);
      await emitMockEvent(page, "run-app", {
        sessionId: "sess-app",
        runId: "run-app",
        seq: 191,
        type: "tool_call_finished",
        stepIndex: 0,
        toolUseId: "tu-list",
        toolName: "find",
        output: { content: [{ type: "text", text: "Cargo.toml\ndocs/\nsrc/" }], isError: false },
        durationMs: 18,
      });
      await emitMockEvent(page, "run-app", {
        sessionId: "sess-app",
        runId: "run-app",
        seq: 192,
        type: "tool_call_started",
        stepIndex: 0,
        toolUseId: "tu-read-cargo",
        toolName: "read",
        arguments: { path: "Cargo.toml" },
      });
      await emitMockEvent(page, "run-app", {
        sessionId: "sess-app",
        runId: "run-app",
        seq: 193,
        type: "tool_call_finished",
        stepIndex: 0,
        toolUseId: "tu-read-cargo",
        toolName: "read",
        output: { content: [{ type: "text", text: "[workspace]" }], isError: false },
        durationMs: 5,
      });
      await expect(transcript.getByRole("button", { name: /已查阅 1 个文件、1 个目录/ })).toBeVisible();

      // 1) 终端命令审批卡：具象规则 + 本工作区持久允许（1px 细边框、无左竖条、默认焦点落拒绝、完整命令不截断）。
      const longCommand =
        "cargo test --workspace --all-targets -- --nocapture --test-threads=4";
      await emitMockEvent(page, "run-app", {
        sessionId: "sess-app",
        runId: "run-app",
        seq: 20,
        type: "approval_requested",
        stepIndex: 0,
        toolUseId: "tu-normal",
        toolName: "exec",
        arguments: { command: longCommand, cwd: "C:\\work\\zach-agent" },
        reason: "执行终端命令需要用户审批",
        rememberOptions: [
          {
            optionId: "cmd_prefix:cargo_test",
            label: "总是允许 `cargo test` 命令",
            payload: { kind: "command_prefix", shell: "gitBash", prefix: ["cargo", "test"] },
          },
        ],
      });

      const normalCard = transcript.locator('[data-approval-card="tu-normal"]');
      await expect(normalCard).toBeVisible();
      await expect(normalCard).toContainText("请求执行终端命令");
      await expect(normalCard).not.toContainText("普通风险");
      await expect(normalCard).not.toContainText("高风险");
      await expect(normalCard.locator("svg").first()).not.toHaveCSS("color", warningColor);
      await expect(normalCard).toContainText(longCommand);
      await expect(normalCard).toContainText("记住授权：总是允许 cargo test 命令");
      await expect(normalCard.getByRole("button", { name: "本会话允许" })).toBeEnabled();
      await expect(normalCard.getByRole("button", { name: "本工作区持久允许" })).toBeEnabled();
      await expect(normalCard.getByRole("button", { name: "拒绝" })).toBeFocused();
      await expect(normalCard.getByRole("button", { name: "仅本次允许" })).toBeVisible();

      const normalStyles = await normalCard.evaluate((el) => {
        const style = window.getComputedStyle(el);
        return {
          borderLeftWidth: style.borderLeftWidth,
          borderTopWidth: style.borderTopWidth,
          boxShadow: style.boxShadow,
        };
      });
      expect(normalStyles.borderLeftWidth).toBe("1px");
      expect(normalStyles.borderTopWidth).toBe("1px");
      expect(normalStyles.boxShadow).not.toBe("none");
      await settleTransitions(page);
      await saveAcceptanceScreenshot(page, testInfo, `t023-approval-normal-${scheme}.png`);

      await normalCard.getByRole("button", { name: "本工作区持久允许" }).click();
      await expect(normalCard).toHaveCount(0);

      // 2) 无 rememberOptions（复杂命令或不可记住越界路径）：隐藏记住按钮、无高风险标签/警告色、完整路径不截断、
      //    支持点击“附带拒绝反馈”输入纠正建议并提交 Deny { feedback }，收敛为轻量单行状态。
      const outsidePath =
        "C:\\Users\\alice\\outside-workspace\\very-long-directory\\production-secrets\\settings.toml";
      await emitMockEvent(page, "run-app", {
        sessionId: "sess-app",
        runId: "run-app",
        seq: 21,
        type: "approval_requested",
        stepIndex: 0,
        toolUseId: "tu-high",
        toolName: "read",
        arguments: { path: outsidePath },
        reason: "目标路径位于当前会话工作区之外，需人工审批",
        rememberOptions: [],
      });

      const noRememberCard = transcript.locator('[data-approval-card="tu-high"]');
      await expect(noRememberCard).toBeVisible();
      await expect(noRememberCard).not.toContainText("高风险");
      await expect(noRememberCard.locator("svg").first()).not.toHaveCSS("color", warningColor);
      await expect(noRememberCard).toContainText(outsidePath);
      await expect(noRememberCard.getByRole("button", { name: "本会话允许" })).toHaveCount(0);
      await expect(noRememberCard.getByRole("button", { name: "本工作区持久允许" })).toHaveCount(0);
      await expect(noRememberCard.getByRole("button", { name: "拒绝" })).toBeFocused();

      await noRememberCard.getByRole("button", { name: "附带纠正反馈" }).click();
      const feedbackInput = noRememberCard.getByLabel("拒绝原因或纠正建议");
      await expect(feedbackInput).toBeFocused();
      await feedbackInput.fill("禁止读取工作区外配置");
      await settleTransitions(page);
      await saveAcceptanceScreenshot(page, testInfo, `t023-approval-high-${scheme}.png`);

      await noRememberCard.getByRole("button", { name: "拒绝" }).click();
      await expect(noRememberCard).toHaveAttribute("data-approval-status", "denied");
      await expect(noRememberCard).toHaveAttribute("role", "status");
      await expect(noRememberCard).toContainText("请求读取文件");
      await expect(noRememberCard).toContainText("已拒绝：禁止读取工作区外配置");
      await expect(noRememberCard.locator("pre")).toHaveCount(0);
      await expect(noRememberCard.getByRole("button")).toHaveCount(0);

      // 2.2) 归属工具行的复杂命令（rememberOptions: []）拒绝审批：无记住按钮，直接拒绝后由对应工具行承接拒绝原因。
      await emitMockEvent(page, "run-app", {
        sessionId: "sess-app",
        runId: "run-app",
        seq: 212,
        type: "tool_call_started",
        stepIndex: 0,
        toolUseId: "tu-denied-row",
        toolName: "exec",
        arguments: { command: "rm -rf /tmp/demo && echo done" },
      });
      await emitMockEvent(page, "run-app", {
        sessionId: "sess-app",
        runId: "run-app",
        seq: 213,
        type: "approval_requested",
        stepIndex: 0,
        toolUseId: "tu-denied-row",
        toolName: "exec",
        arguments: { command: "rm -rf /tmp/demo && echo done" },
        reason: "复合或高危命令不支持记住授权",
        rememberOptions: [],
      });
      const deniedRowCard = transcript.locator('[data-approval-card="tu-denied-row"]');
      await expect(deniedRowCard).toBeVisible();
      await expect(deniedRowCard.getByRole("button", { name: "本会话允许" })).toHaveCount(0);
      await deniedRowCard.getByRole("button", { name: "拒绝" }).click();
      await expect(deniedRowCard).toHaveCount(0);
      await emitMockEvent(page, "run-app", {
        sessionId: "sess-app",
        runId: "run-app",
        seq: 214,
        type: "tool_call_finished",
        stepIndex: 0,
        toolUseId: "tu-denied-row",
        toolName: "exec",
        output: { content: [{ type: "text", text: "用户拒绝了本次工具调用" }], isError: true },
        durationMs: 2,
      });
      await expect(
        transcript.locator('[data-timeline-row="tool"]', { hasText: "rm -rf /tmp/demo && echo done" }).locator("> p"),
      ).toHaveText("用户拒绝了本次工具调用");

      // 2.5) edit 审批卡：路径下方呈现 diff 变更预览，获批后直接退场不留大 diff 框。
      await emitMockEvent(page, "run-app", {
        sessionId: "sess-app",
        runId: "run-app",
        seq: 215,
        type: "approval_requested",
        stepIndex: 0,
        toolUseId: "tu-edit",
        toolName: "edit",
        arguments: {
          path: "src/features/chat/ApprovalCard.tsx",
          edits: [{ old: 'return "请求列举目录";', new: 'return "请求列出目录";' }],
        },
        reason: "编辑工作区内源码文件需要确认",
        rememberOptions: [],
      });
      const editCard = transcript.locator('[data-approval-card="tu-edit"]');
      await expect(editCard).toBeVisible();
      await expect(editCard).toContainText("src/features/chat/ApprovalCard.tsx");
      await expect(editCard.locator('[data-diff-line="del"]:visible')).toContainText("请求列举目录");
      await expect(editCard.locator('[data-diff-line="add"]:visible')).toContainText("请求列出目录");
      await settleTransitions(page);
      await saveAcceptanceScreenshot(page, testInfo, `t051-approval-file-edit-${scheme}.png`);
      await editCard.getByRole("button", { name: "仅本次允许" }).click();
      await expect(editCard).toHaveCount(0);

      // 3) 待审批期间按 Escape 触发 cancel_run，无工具行兜底的未决卡立即收敛为无框单行“已中止”。
      await emitMockEvent(page, "run-app", {
        sessionId: "sess-app",
        runId: "run-app",
        seq: 22,
        type: "approval_requested",
        stepIndex: 0,
        toolUseId: "tu-abort",
        toolName: "write",
        arguments: { path: "C:\\work\\zach-agent\\notes.md" },
        reason: "写入文件需要审批",
        rememberOptions: [],
      });
      const abortCard = transcript.locator('[data-approval-card="tu-abort"]');
      await expect(abortCard).toBeVisible();
      await expect(abortCard.getByRole("button", { name: "拒绝" })).toBeFocused();

      await page.keyboard.press("Escape");
      await expect(abortCard).toHaveAttribute("data-approval-status", "aborted");
      await expect(abortCard).toHaveAttribute("role", "status");
      await expect(abortCard).toContainText("请求写入文件");
      await expect(abortCard).toContainText("已中止");
      await expect(abortCard.locator("pre")).toHaveCount(0);
      await expect(abortCard.getByRole("button")).toHaveCount(0);
      const stoppedLabel = transcript.getByText("已停止生成");
      await expect(stoppedLabel).toBeVisible();
      await stoppedLabel.scrollIntoViewIfNeeded();
      await settleTransitions(page);
      await saveAcceptanceScreenshot(page, testInfo, `t023-approval-converged-${scheme}.png`);

      // 工作区持久授权后刷新策略：进设置页「安全与权限」应能看到刚刚记住的工作区信任条目。
      await openSettingsTab(page, "安全与权限");
      const trustGroup = page.locator('[data-security-group="workspace-trust"]');
      await expect(trustGroup.getByRole("region", { name: "C:\\work\\zach-agent" })).toBeVisible();
      await expect(trustGroup.getByText("cargo test")).toBeVisible();

      const calls = await readInvokedCalls(page);
      expect(
        calls.filter((call) => call.cmd === "resolve_approval").map((call) => call.args),
      ).toEqual([
        {
          input: {
            sessionId: "sess-app",
            runId: "run-app",
            toolUseId: "tu-list",
            decision: { kind: "approve_once" },
          },
        },
        {
          input: {
            sessionId: "sess-app",
            runId: "run-app",
            toolUseId: "tu-normal",
            decision: {
              kind: "approve_and_remember",
              optionId: "cmd_prefix:cargo_test",
              scope: "workspace",
            },
          },
        },
        {
          input: {
            sessionId: "sess-app",
            runId: "run-app",
            toolUseId: "tu-high",
            decision: { kind: "deny", feedback: "禁止读取工作区外配置" },
          },
        },
        {
          input: {
            sessionId: "sess-app",
            runId: "run-app",
            toolUseId: "tu-denied-row",
            decision: { kind: "deny" },
          },
        },
        {
          input: {
            sessionId: "sess-app",
            runId: "run-app",
            toolUseId: "tu-edit",
            decision: { kind: "approve_once" },
          },
        },
      ]);
      expect(calls.some((call) => call.cmd === "cancel_run")).toBe(true);
      expectNoRuntimeErrors(errors);
    });

    test("输入舱权限模式胶囊切换、Shift+Tab 快捷键、read_only 单行提示与未绑工作区记住禁用", async ({
      page,
    }, testInfo) => {
      const errors = trackPageErrors(page);
      const now = Date.now();

      await installTauriMock(page, {
        platform: "windows",
        apiKeyConfigured: true,
        initialSessions: [
          {
            id: "sess-mode",
            title: "既有协作会话",
            model: "claude-sonnet-4-5",
            approvalMode: "auto_edit",
            createdAtMs: now - 5_000,
            updatedAtMs: now,
            isActive: false,
          },
        ],
        sendPlans: [
          {
            kind: "stream",
            sessionId: "sess-unbound",
            runId: "run-unbound",
            chunks: [{ delayMs: 10, thinking: "检查外部工具" }],
            holdOpen: true,
          },
          {
            kind: "stream",
            sessionId: "sess-mode",
            runId: "run-mode-2",
            chunks: [{ delayMs: 10, delta: "已按最新模式响应" }],
          },
        ],
      });
      await page.goto("/");

      const composer = getComposer(page);

      // 1. 在已有会话中点击胶囊切换与 Shift+Tab 快捷键联动。
      const modeTrigger = page.getByRole("button", { name: "权限模式：标准协作" });
      await expect(modeTrigger).toBeVisible();
      await modeTrigger.click();

      const modeDialog = page.getByRole("dialog", { name: "会话权限模式" });
      await expect(modeDialog).toBeVisible();
      await expect(modeDialog.getByRole("radio", { name: /仅查看/ })).toBeVisible();
      await expect(modeDialog.getByRole("radio", { name: /标准协作/ })).toBeVisible();
      await expect(modeDialog.getByRole("radio", { name: /完全自主/ })).toBeVisible();
      await settleTransitions(page);
      await saveAcceptanceScreenshot(page, testInfo, `t109-approval-mode-popover-${scheme}.png`);

      // 打开浮层时在输入框按 Shift+Tab 不误切换模式；先 Esc 收起。
      await page.keyboard.press("Escape");
      await expect(modeDialog).toBeHidden();
      await expect(modeTrigger).toBeFocused();

      // 焦点在非文本框按钮上按 Shift+Tab 走反向焦点遍历，不切换模式。
      await page.keyboard.press("Shift+Tab");
      await expect(page.getByRole("button", { name: "权限模式：标准协作" })).toBeVisible();

      // 聚焦 <textarea> 按 Shift+Tab 循环切至「完全自主」，再按切至「仅查看」展示克制单行提示。
      await composer.focus();
      await composer.press("Shift+Tab");
      await expect(page.getByRole("button", { name: "权限模式：完全自主" })).toBeVisible();
      await expect(composer).toBeFocused();

      await composer.press("Shift+Tab");
      await expect(page.getByRole("button", { name: "权限模式：仅查看" })).toBeVisible();
      const readOnlyHint = page.locator("[data-read-only-hint]");
      await expect(readOnlyHint).toBeVisible();
      await expect(readOnlyHint).toHaveText("仅查看模式：禁止修改文件与执行命令");
      await assertChatLayoutInvariants(page);
      await assertNoWorkbenchHorizontalOverflow(page);
      await settleTransitions(page);
      await saveAcceptanceScreenshot(page, testInfo, `t109-read-only-composer-${scheme}.png`);

      // 2. 新建空白会话：未落库切换为「仅查看」并在未绑定工作区下验证首条发送携带 approvalMode，
      //    且未绑定工作区触发审批时「本工作区持久允许」禁用、「本会话允许」可用。
      await page.getByRole("button", { name: "新建会话" }).click();
      await expect(page.getByRole("button", { name: "权限模式：标准协作" })).toBeVisible();
      await page.getByRole("button", { name: "权限模式：标准协作" }).click();
      await page.getByRole("dialog", { name: "会话权限模式" }).getByRole("radio", { name: /仅查看/ }).click();
      await expect(page.getByRole("button", { name: "权限模式：仅查看" })).toBeVisible();
      await expect(page.locator("[data-read-only-hint]")).toBeVisible();

      await sendChatMessage(page, "请执行外部工具");
      const transcript = getTranscript(page);
      await expect(transcript.getByRole("status")).toContainText("正在思考");

      await emitMockEvent(page, "run-unbound", {
        sessionId: "sess-unbound",
        runId: "run-unbound",
        seq: 10,
        type: "approval_requested",
        stepIndex: 0,
        toolUseId: "tu-ext",
        toolName: "custom_plugin_tool",
        arguments: { target: "demo" },
        reason: "调用外部工具 `custom_plugin_tool` 需要确认",
        rememberOptions: [
          {
            optionId: "tool:custom_plugin_tool",
            label: "总是允许工具 `custom_plugin_tool`",
            payload: { kind: "tool", toolName: "custom_plugin_tool" },
          },
        ],
      });
      const extCard = transcript.locator('[data-approval-card="tu-ext"]');
      await expect(extCard).toBeVisible();
      await expect(extCard.getByRole("button", { name: "本会话允许" })).toBeEnabled();
      await expect(extCard.getByRole("button", { name: "本工作区持久允许" })).toBeDisabled();
      await extCard.getByRole("button", { name: "本会话允许" }).click();
      await expect(extCard).toHaveCount(0);
      await page.keyboard.press("Escape");

      // 3. 切回已有会话「既有协作会话」，确认其持久化后的模式仍为「仅查看」，再切回「标准协作」并发送。
      await page.getByRole("button", { name: "既有协作会话", exact: true }).click();
      await expect(page.getByRole("button", { name: "权限模式：仅查看" })).toBeVisible();
      await composer.focus();
      await composer.press("Shift+Tab");
      await expect(page.getByRole("button", { name: "权限模式：标准协作" })).toBeVisible();
      await expect(page.locator("[data-read-only-hint]")).toHaveCount(0);

      await sendChatMessage(page, "继续分析");
      await expect(transcript).toContainText("已按最新模式响应");

      const calls = await readInvokedCalls(page);
      expect(
        calls.filter((call) => call.cmd === "set_session_approval_mode").map((call) => call.args),
      ).toEqual([
        { input: { sessionId: "sess-mode", approvalMode: "full_auto" } },
        { input: { sessionId: "sess-mode", approvalMode: "read_only" } },
        { input: { sessionId: "sess-mode", approvalMode: "auto_edit" } },
      ]);
      expect(calls.filter((call) => call.cmd === "send_message").map((call) => call.args)).toEqual([
        expect.objectContaining({
          input: { sessionId: null, content: "请执行外部工具", approvalMode: "read_only" },
        }),
        expect.objectContaining({
          input: { sessionId: "sess-mode", content: "继续分析" },
        }),
      ]);
      expect(
        calls.filter((call) => call.cmd === "resolve_approval").map((call) => call.args),
      ).toEqual([
        {
          input: {
            sessionId: "sess-unbound",
            runId: "run-unbound",
            toolUseId: "tu-ext",
            decision: {
              kind: "approve_and_remember",
              optionId: "tool:custom_plugin_tool",
              scope: "session",
            },
          },
        },
      ]);
      expectNoRuntimeErrors(errors);
    });
  });
}
