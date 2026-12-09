import { expect, test } from "@playwright/test";
import type { Page } from "@playwright/test";

import {
  emitMockEvent,
  finishMockRun,
  installTauriMock,
  readInvokedCalls,
} from "./tauri-mock";
import { DUAL_SCHEMES, saveAcceptanceScreenshot, shouldRunFunctionalScheme } from "./screenshot";

// 被取消的过渡也算落定：贴底跟随（T-042）滚动时悬停变色过渡可能中途取消，finished 以 AbortError 拒绝。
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

for (const scheme of DUAL_SCHEMES) {
  test.describe(`流内审批卡与会话工作区（${scheme}）`, () => {
    test.use({ colorScheme: scheme });

    if (shouldRunFunctionalScheme(scheme)) {
    test("工作区触发器、弹层绑定/解绑与 INVALID_WORKSPACE 就地恢复", async ({ page }, testInfo) => {
      const pageErrors: string[] = [];
      page.on("pageerror", (error) => pageErrors.push(error.message));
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
            createdAtMs: now - 5_000,
            updatedAtMs: now,
            isActive: false,
          },
          {
            id: "sess-existing",
            title: "既有工作区历史",
            model: "claude-sonnet-4-5",
            workspaceRoot: "C:\\work\\project-existing",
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
      await settle(page);
      await saveAcceptanceScreenshot(page, testInfo, `t028-workspace-popover-${scheme}.png`);

      await page.keyboard.press("Escape");
      await expect(popover).toBeHidden();

      // 已绑目录失效时发送消息返回 INVALID_WORKSPACE，内联出现重选与解除绑定入口。
      const composer = page.getByLabel("输入消息");
      await composer.fill("列出仓库文件");
      await composer.press("Enter");

      const alert = page.getByRole("alert");
      await expect(alert).toContainText("工作区路径不可用");
      const reselectBtn = alert.getByRole("button", { name: "重选工作区" });
      const clearBtn = alert.getByRole("button", { name: "解除绑定" });
      await expect(reselectBtn).toBeVisible();
      await expect(clearBtn).toBeVisible();
      await settle(page);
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
      await page.getByRole("dialog", { name: "会话工作区" }).getByRole("button", { name: /project-existing/ }).click();
      await expect(
        page.getByRole("button", { name: "当前工作区：C:\\work\\project-existing" }),
      ).toBeVisible();

      // 选择“不使用工作区”退回纯对话模式并可正常发送。
      await page.getByRole("button", { name: "当前工作区：C:\\work\\project-existing" }).click();
      await page.getByRole("dialog", { name: "会话工作区" }).getByRole("button", { name: /不使用工作区/ }).click();
      await expect(page.getByRole("button", { name: "绑定会话工作区" })).toBeVisible();

      await composer.press("Enter");
      await expect(page.getByLabel("对话记录")).toContainText("已收到：列出仓库文件");

      const calls = await readInvokedCalls(page);
      expect(calls.some((call) => call.cmd === "plugin:dialog|open")).toBe(true);
      expect(
        calls.filter((call) => call.cmd === "set_session_workspace").map((call) => call.args),
      ).toEqual([
        { input: { sessionId: "sess-ws", workspaceRoot: "C:\\work\\project-recovered" } },
        { input: { sessionId: "sess-ws", workspaceRoot: "C:\\work\\project-existing" } },
        { input: { sessionId: "sess-ws", workspaceRoot: null } },
      ]);
      expect(pageErrors).toEqual([]);
    });

    test("浏览器预览模式显示工作区不可用且不触发桌面 dialog 插件", async ({ page }, testInfo) => {
      const pageErrors: string[] = [];
      page.on("pageerror", (error) => pageErrors.push(error.message));

      // 不注入 Tauri mock，模拟 `bun run dev` 纯浏览器预览。
      await page.goto("/");
      await expect(page.getByRole("heading", { name: "当前为浏览器预览模式" })).toBeVisible();

      const trigger = page.getByRole("button", { name: "绑定会话工作区" });
      await expect(trigger).toContainText("工作区不可用");
      await trigger.click();

      const popover = page.getByRole("dialog", { name: "会话工作区" });
      await expect(popover).toBeVisible();
      await expect(popover).toContainText("当前为浏览器预览模式，选择或绑定本地工作区仅在桌面应用中可用");
      await expect(popover.getByRole("button", { name: "打开文件夹..." })).toHaveCount(0);
      await settle(page);
      await saveAcceptanceScreenshot(page, testInfo, `t023-preview-workspace-${scheme}.png`);
      expect(pageErrors).toEqual([]);
    });
    }

    test("流内审批卡：普通/高风险形态、默认焦点落拒绝、审批收敛与停止中止", async ({ page }, testInfo) => {
      const pageErrors: string[] = [];
      page.on("pageerror", (error) => pageErrors.push(error.message));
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

      const composer = page.getByLabel("输入消息");
      await composer.fill("运行测试并核对外部配置");
      await composer.press("Enter");

      const transcript = page.getByLabel("对话记录");
      await expect(transcript.getByRole("status")).toContainText("正在思考");
      // 运行中工作区触发器必须禁用。
      await expect(
        page.getByRole("button", { name: "当前工作区：C:\\work\\zach-agent" }),
      ).toBeDisabled();

      // 0) 常规 file_list（path: "." + 后端默认回退黑话）：统一标题动词为“列出”、过滤黑话、还原工作区目录路径、整卡中性静谧。
      await emitMockEvent(page, "run-app", {
        sessionId: "sess-app",
        runId: "run-app",
        seq: 18,
        type: "tool_call_started",
        stepIndex: 0,
        toolUseId: "tu-list",
        toolName: "file_list",
        arguments: { path: "." },
      });
      await emitMockEvent(page, "run-app", {
        sessionId: "sess-app",
        runId: "run-app",
        seq: 19,
        type: "approval_requested",
        stepIndex: 0,
        toolUseId: "tu-list",
        toolName: "file_list",
        arguments: { path: "." },
        reason: "工具 `file_list` 未命中任何放行规则，按默认策略需人工审批",
        riskLevel: "medium",
      });

      const listCard = transcript.locator('[data-approval-card="tu-list"]');
      await expect(listCard).toBeVisible();
      await expect(listCard).toContainText("请求列出目录");
      await expect(listCard).not.toContainText("普通风险");
      await expect(listCard).not.toContainText("未命中任何放行规则");
      await expect(listCard).toContainText("C:\\work\\zach-agent");
      await expect(listCard.locator(".text-warning")).toHaveCount(0);
      await expect(listCard.getByRole("button", { name: "本会话始终允许" })).toBeVisible();
      await expect(listCard.getByRole("button", { name: "拒绝" })).toBeFocused();
      await expect(composer).toHaveAttribute("placeholder", "请先处理上方审批请求");
      await expect(page.getByRole("button", { name: "停止生成" })).not.toHaveClass(/bg-ink/);
      await settle(page);
      await saveAcceptanceScreenshot(page, testInfo, `t051-approval-file-list-${scheme}.png`);

      await listCard.getByRole("button", { name: "仅本次允许" }).click();
      // T-053：批准通过后审批卡直接退场，工具行正常完成并与后续只读工具合并进探索簇，零大卡片残留。
      await expect(listCard).toHaveCount(0);
      await emitMockEvent(page, "run-app", {
        sessionId: "sess-app",
        runId: "run-app",
        seq: 191,
        type: "tool_call_finished",
        stepIndex: 0,
        toolUseId: "tu-list",
        toolName: "file_list",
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
        toolName: "file_read",
        arguments: { path: "Cargo.toml" },
      });
      await emitMockEvent(page, "run-app", {
        sessionId: "sess-app",
        runId: "run-app",
        seq: 193,
        type: "tool_call_finished",
        stepIndex: 0,
        toolUseId: "tu-read-cargo",
        toolName: "file_read",
        output: { content: [{ type: "text", text: "[workspace]" }], isError: false },
        durationMs: 5,
      });
      await expect(transcript.getByRole("button", { name: /已查阅 1 个文件、1 个目录/ })).toBeVisible();

      // 1) 普通风险终端命令审批卡：三按钮（左下本会话始终允许 + 右下拒绝/仅本次允许）、无左彩条、无阴影、默认焦点落“拒绝”、完整命令不截断。
      const longCommand =
        "cargo test --workspace --all-targets -- --nocapture --test-threads=4";
      await emitMockEvent(page, "run-app", {
        sessionId: "sess-app",
        runId: "run-app",
        seq: 20,
        type: "approval_requested",
        stepIndex: 0,
        toolUseId: "tu-normal",
        toolName: "terminal_exec",
        arguments: { command: longCommand, cwd: "C:\\work\\zach-agent" },
        reason: "执行终端命令需要用户审批",
        riskLevel: "medium",
      });

      const normalCard = transcript.locator('[data-approval-card="tu-normal"]');
      await expect(normalCard).toBeVisible();
      await expect(normalCard).toContainText("请求执行终端命令");
      await expect(normalCard).not.toContainText("普通风险");
      await expect(normalCard.locator(".text-warning")).toHaveCount(0);
      await expect(normalCard).toContainText(longCommand);
      await expect(normalCard.getByRole("button", { name: "本会话始终允许" })).toBeVisible();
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
      await settle(page);
      await saveAcceptanceScreenshot(page, testInfo, `t023-approval-normal-${scheme}.png`);

      await normalCard.getByRole("button", { name: "仅本次允许" }).click();
      await expect(normalCard).toHaveCount(0);

      // 2) 高风险审批卡（无工具行兜底）：隐藏“始终允许”、bg-warning-soft、完整外部路径不截断、默认焦点落“拒绝”；
      //    点击拒绝后收敛为无边框、无详情块的单行轻量状态行。
      const outsidePath =
        "C:\\Users\\alice\\outside-workspace\\very-long-directory\\production-secrets\\settings.toml";
      await emitMockEvent(page, "run-app", {
        sessionId: "sess-app",
        runId: "run-app",
        seq: 21,
        type: "approval_requested",
        stepIndex: 0,
        toolUseId: "tu-high",
        toolName: "file_read",
        arguments: { path: outsidePath },
        reason: "目标路径位于当前会话工作区之外，需高风险审批",
        riskLevel: "high",
      });

      const highCard = transcript.locator('[data-approval-card="tu-high"]');
      await expect(highCard).toBeVisible();
      await expect(highCard).toContainText("高风险");
      await expect(highCard.locator("svg.text-warning")).toHaveCount(1);
      await expect(highCard).toContainText(outsidePath);
      await expect(highCard.locator("pre")).toHaveClass(/bg-warning-soft/);
      await expect(highCard.getByRole("button", { name: "本会话始终允许" })).toHaveCount(0);
      await expect(highCard.getByRole("button", { name: "拒绝" })).toBeFocused();
      await settle(page);
      await saveAcceptanceScreenshot(page, testInfo, `t023-approval-high-${scheme}.png`);

      await highCard.getByRole("button", { name: "拒绝" }).click();
      await expect(highCard).toHaveAttribute("data-approval-status", "denied");
      await expect(highCard).toHaveAttribute("role", "status");
      await expect(highCard).toContainText("请求读取文件");
      await expect(highCard).toContainText("已拒绝：用户拒绝了本次工具调用");
      await expect(highCard.locator("pre")).toHaveCount(0);
      await expect(highCard.getByRole("button")).toHaveCount(0);

      // 2.2) 归属工具行的拒绝审批：点击拒绝后大卡片直接退场，由对应工具行以红字承接拒绝原因。
      await emitMockEvent(page, "run-app", {
        sessionId: "sess-app",
        runId: "run-app",
        seq: 212,
        type: "tool_call_started",
        stepIndex: 0,
        toolUseId: "tu-denied-row",
        toolName: "terminal_exec",
        arguments: { command: "rm -rf /tmp/demo" },
      });
      await emitMockEvent(page, "run-app", {
        sessionId: "sess-app",
        runId: "run-app",
        seq: 213,
        type: "approval_requested",
        stepIndex: 0,
        toolUseId: "tu-denied-row",
        toolName: "terminal_exec",
        arguments: { command: "rm -rf /tmp/demo" },
        reason: "删除命令需高风险确认",
        riskLevel: "high",
      });
      const deniedRowCard = transcript.locator('[data-approval-card="tu-denied-row"]');
      await expect(deniedRowCard).toBeVisible();
      await deniedRowCard.getByRole("button", { name: "拒绝" }).click();
      await expect(deniedRowCard).toHaveCount(0);
      await emitMockEvent(page, "run-app", {
        sessionId: "sess-app",
        runId: "run-app",
        seq: 214,
        type: "tool_call_finished",
        stepIndex: 0,
        toolUseId: "tu-denied-row",
        toolName: "terminal_exec",
        output: { content: [{ type: "text", text: "用户拒绝了本次工具调用" }], isError: true },
        durationMs: 2,
      });
      await expect(
        transcript.locator('[data-timeline-row="tool"]', { hasText: "rm -rf /tmp/demo" }).locator("> p"),
      ).toHaveText("用户拒绝了本次工具调用");

      // 2.5) file_edit 审批卡：路径下方呈现灰阶 diff 变更预览，获批后直接退场不留大 diff 框。
      await emitMockEvent(page, "run-app", {
        sessionId: "sess-app",
        runId: "run-app",
        seq: 215,
        type: "approval_requested",
        stepIndex: 0,
        toolUseId: "tu-edit",
        toolName: "file_edit",
        arguments: {
          path: "src/features/chat/ApprovalCard.tsx",
          old_string: 'return "请求列举目录";',
          new_string: 'return "请求列出目录";',
        },
        reason: "编辑工作区内源码文件需要确认",
        riskLevel: "medium",
      });
      const editCard = transcript.locator('[data-approval-card="tu-edit"]');
      await expect(editCard).toBeVisible();
      await expect(editCard).toContainText("src/features/chat/ApprovalCard.tsx");
      await expect(editCard.locator('[data-diff-line="del"]')).toContainText("请求列举目录");
      await expect(editCard.locator('[data-diff-line="add"]')).toContainText("请求列出目录");
      await settle(page);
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
        toolName: "file_write",
        arguments: { path: "C:\\work\\zach-agent\\notes.md" },
        reason: "写入文件需要审批",
        riskLevel: "medium",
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
      await settle(page);
      await saveAcceptanceScreenshot(page, testInfo, `t023-approval-converged-${scheme}.png`);

      const calls = await readInvokedCalls(page);
      expect(
        calls.filter((call) => call.cmd === "resolve_approval").map((call) => call.args),
      ).toEqual([
        {
          input: {
            sessionId: "sess-app",
            runId: "run-app",
            toolUseId: "tu-list",
            decision: "once",
          },
        },
        {
          input: {
            sessionId: "sess-app",
            runId: "run-app",
            toolUseId: "tu-normal",
            decision: "once",
          },
        },
        {
          input: {
            sessionId: "sess-app",
            runId: "run-app",
            toolUseId: "tu-high",
            decision: "deny",
          },
        },
        {
          input: {
            sessionId: "sess-app",
            runId: "run-app",
            toolUseId: "tu-denied-row",
            decision: "deny",
          },
        },
        {
          input: {
            sessionId: "sess-app",
            runId: "run-app",
            toolUseId: "tu-edit",
            decision: "once",
          },
        },
      ]);
      expect(calls.some((call) => call.cmd === "cancel_run")).toBe(true);
      expect(pageErrors).toEqual([]);
    });

    if (shouldRunFunctionalScheme(scheme)) {
    test("多会话并行：后台审批卡不抢当前焦点，切回后保持待审批并可提交始终允许", async ({ page }) => {
      const pageErrors: string[] = [];
      page.on("pageerror", (error) => pageErrors.push(error.message));
      const now = Date.now();

      await installTauriMock(page, {
      platform: "windows",
      apiKeyConfigured: true,
        initialSessions: [
          {
            id: "sess-bg-1",
            title: "后台待审批会话",
            model: "claude-sonnet-4-5",
            workspaceRoot: "C:\\work\\repo-1",
            createdAtMs: now - 1_000,
            updatedAtMs: now,
            isActive: false,
          },
          {
            id: "sess-fg-2",
            title: "当前输入会话",
            model: "claude-sonnet-4-5",
            workspaceRoot: "C:\\work\\repo-2",
            createdAtMs: now - 2_000,
            updatedAtMs: now - 1_000,
            isActive: false,
          },
        ],
        sendPlans: [
          {
            kind: "stream",
            sessionId: "sess-bg-1",
            runId: "run-bg-1",
            chunks: [{ delayMs: 10, thinking: "后台处理中" }],
            holdOpen: true,
          },
        ],
      });
      await page.goto("/");

      const composer = page.getByLabel("输入消息");
      await composer.fill("在后台改写文档");
      await composer.press("Enter");
      await expect(page.getByLabel("对话记录").getByRole("status")).toContainText("正在思考");

      // 切换到另一个会话并聚焦输入框。
      await page.locator('[data-session-id="sess-fg-2"] > button').click();
      await composer.click();
      await expect(composer).toBeFocused();

      // 后台会话触发审批请求：不得抢走当前会话焦点，也不得在当前会话渲染审批卡。
      await emitMockEvent(page, "run-bg-1", {
        sessionId: "sess-bg-1",
        runId: "run-bg-1",
        seq: 30,
        type: "approval_requested",
        stepIndex: 0,
        toolUseId: "tu-bg",
        toolName: "file_write",
        arguments: { path: "C:\\work\\repo-1\\CHANGELOG.md" },
        reason: "写入文件需要用户审批",
        riskLevel: "medium",
      });

      await expect(composer).toBeFocused();
      await expect(page.locator('[data-approval-card="tu-bg"]')).toHaveCount(0);

      // 切回后台会话：待审批卡仍在，焦点落“拒绝”，点击“本会话始终允许”正常收敛。
      await page.locator('[data-session-id="sess-bg-1"] > button').click();
      const bgCard = page.locator('[data-approval-card="tu-bg"]');
      await expect(bgCard).toBeVisible();
      await expect(bgCard.getByRole("button", { name: "拒绝" })).toBeFocused();

      await bgCard.getByRole("button", { name: "本会话始终允许" }).click();
      await expect(bgCard).toHaveCount(0);
      const bgCalls = await readInvokedCalls(page);
      expect(
        bgCalls.filter((call) => call.cmd === "resolve_approval").map((call) => call.args),
      ).toEqual([
        {
          input: {
            sessionId: "sess-bg-1",
            runId: "run-bg-1",
            toolUseId: "tu-bg",
            decision: "always",
          },
        },
      ]);

      await finishMockRun(page, "run-bg-1", "completed");
      expect(pageErrors).toEqual([]);
    });
    }
  });
}
