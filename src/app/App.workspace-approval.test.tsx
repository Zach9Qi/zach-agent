import { render, screen, waitFor, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { afterEach, describe, expect, it } from "vitest";

import { THEME_STORAGE_KEY } from "@/lib/theme";
import type { SessionSummaryDto } from "@/types/ipc-chat";

import { App } from "./App";
import {
  pasteInto,
  resetDesktopTestEnv,
  setupDesktopMock,
  submitText,
} from "./tests/desktop-harness.test.helper";

afterEach(() => {
  resetDesktopTestEnv();
});

describe("App 桌面工作台：工作区绑定与流内审批联动", () => {
  it("空白新会话预绑工作区随首次 send_message 透传，INVALID_WORKSPACE 就地重选后重试成功", async () => {
    const harness = setupDesktopMock({ platform: "windows", apiKeyConfigured: true });
    harness.dialogPaths.push("C:\\work\\stale-dir", "C:\\work\\valid-dir");
    render(<App />);

    await screen.findByRole("heading", { level: 1, name: "开始新对话" });

    // 在空白新会话打开工作区浮层并选定预绑目录（不提供手填输入框）。
    await userEvent.setup({ delay: null }).click(screen.getByRole("button", { name: "绑定会话工作区" }));
    const workspaceDialog = screen.getByRole("dialog", { name: "会话工作区" });
    expect(within(workspaceDialog).queryByRole("textbox")).toBeNull();
    await userEvent.setup({ delay: null }).click(within(workspaceDialog).getByRole("button", { name: "打开文件夹..." }));
    expect(screen.getByRole("button", { name: "当前工作区：C:\\work\\stale-dir" })).toBeInTheDocument();
    // 尚未建会话，不调用 set_session_workspace。
    expect(harness.workspaceInputs).toHaveLength(0);

    // 首次发送模拟后端返回 INVALID_WORKSPACE：展示内联“重选工作区/解除绑定”。
    harness.failNextSend = {
      code: "INVALID_WORKSPACE",
      message: "目录不存在",
      retryable: false,
    };
    await submitText(screen.getByLabelText("输入消息"), "读取仓库 README");
    const alert = await screen.findByRole("alert");
    expect(alert).toHaveTextContent("工作区路径不可用");
    expect(harness.sendInputs[0]).toEqual({
      sessionId: null,
      content: "读取仓库 README",
      workspaceRoot: "C:\\work\\stale-dir",
    });

    // 点击“重选工作区”更新预绑路径并清除报错条，再次发送携带新 workspaceRoot。
    await userEvent.setup({ delay: null }).click(within(alert).getByRole("button", { name: "重选工作区" }));
    await waitFor(() => {
      expect(screen.queryByRole("alert")).not.toBeInTheDocument();
    });
    expect(screen.getByRole("button", { name: "当前工作区：C:\\work\\valid-dir" })).toBeInTheDocument();

    await userEvent.setup({ delay: null }).type(screen.getByLabelText("输入消息"), "{enter}");
    await waitFor(() => {
      expect(harness.sendInputs).toHaveLength(2);
    });
    expect(harness.sendInputs[1]).toEqual({
      sessionId: null,
      content: "读取仓库 README",
      workspaceRoot: "C:\\work\\valid-dir",
    });
    expect(screen.getByRole("button", { name: "当前工作区：C:\\work\\valid-dir" })).toBeDisabled();
  });

  it("resolve_approval 报错恢复待审重试、返回 resolved: false 收敛为已中止，且已结束会话切回不残留孤立审批卡", async () => {
    const now = Date.now();
    const harness = setupDesktopMock({
      platform: "windows",
      apiKeyConfigured: true,
      initialSessions: [
        {
          id: "s-one",
          title: "审批恢复会话",
          model: "claude-sonnet-4-5",
          workspaceRoot: "C:\\work\\repo",
          approvalMode: "auto_edit",
          createdAtMs: now - 1000,
          updatedAtMs: now,
          isActive: false,
        },
        {
          id: "s-two",
          title: "对照会话",
          model: "claude-sonnet-4-5",
          approvalMode: "auto_edit",
          createdAtMs: now - 2000,
          updatedAtMs: now - 1000,
          isActive: false,
        },
      ],
      initialMessages: {
        "s-two": [{ id: "m-s2", role: "user", content: "对照历史消息", createdAtMs: now - 1500 }],
      },
    });
    render(<App />);

    await screen.findByRole("heading", { level: 1, name: "开始新对话" });
    await submitText(screen.getByLabelText("输入消息"), "执行双审批校验");
    await waitFor(() => {
      expect(harness.channels.has("run-1")).toBe(true);
    });

    const base = { sessionId: "s-one", runId: "run-1" };

    // 卡 1：首次 resolve_approval 抛 INVALID_INPUT -> 恢复 pending 并展示卡片内 alert -> 再次点击成功收敛。
    harness.emit("run-1", {
      ...base,
      seq: 0,
      type: "approval_requested",
      stepIndex: 0,
      toolUseId: "tu-retry",
      toolName: "write",
      arguments: { path: "C:\\work\\repo\\a.txt" },
      reason: "写入文件需审批",
      rememberOptions: [
        { optionId: "tool:write", label: "写入文件", payload: { kind: "tool", toolName: "write" } },
      ],
    });

    const card1 = (await screen.findByText("请求写入文件")).closest("[data-approval-card]") as HTMLElement;
    harness.resolveApprovalQueue.push({
      error: { code: "INVALID_INPUT", message: "高风险策略拒绝升级", retryable: false },
    });
    await userEvent.setup({ delay: null }).click(within(card1).getByRole("button", { name: /^本会话允许/ }));

    const cardAlert = await within(card1).findByRole("alert");
    expect(cardAlert).toHaveTextContent("高风险策略拒绝升级");
    expect(card1).toHaveAttribute("data-approval-status", "pending");

    harness.resolveApprovalQueue.push({ resolved: true });
    await userEvent.setup({ delay: null }).click(within(card1).getByRole("button", { name: "仅本次允许" }));
    await waitFor(() => {
      expect(harness.resolveApprovalInputs).toHaveLength(2);
    });
    harness.emit("run-1", {
      ...base,
      seq: 1,
      type: "approval_resolved",
      stepIndex: 0,
      toolUseId: "tu-retry",
      approved: true,
    });
    // 审批通过后卡片直接退场并从会话状态清理，不再滞留大框占位。
    expect(document.querySelector('[data-approval-card="tu-retry"]')).toBeNull();
    expect(screen.queryByText("已允许本次")).toBeNull();

    // 卡 2：后端因竞态返回 { resolved: false } -> 立即从 submitting 收敛为无框单行 aborted（已中止），不永久置灰卡死。
    harness.emit("run-1", {
      ...base,
      seq: 2,
      type: "approval_requested",
      stepIndex: 0,
      toolUseId: "tu-stale",
      toolName: "exec",
      arguments: { command: "git status" },
      reason: "终端命令需审批",
      rememberOptions: [],
    });
    const card2 = (await screen.findByText("请求执行终端命令")).closest("[data-approval-card]") as HTMLElement;
    harness.resolveApprovalQueue.push({ resolved: false });
    await userEvent.setup({ delay: null }).click(within(card2).getByRole("button", { name: "仅本次允许" }));
    await waitFor(() => {
      const converged = document.querySelector('[data-approval-card="tu-stale"]') as HTMLElement;
      expect(converged).not.toBeNull();
      expect(converged).toHaveAttribute("data-approval-status", "aborted");
      expect(converged).toHaveAttribute("role", "status");
      expect(converged.querySelector("pre")).toBeNull();
      expect(converged).toHaveTextContent("已中止");
      expect(within(converged).queryAllByRole("button")).toHaveLength(0);
    });

    // 完成第 1 轮并再完成第 2 轮普通问答；切到 s-two 再切回 s-one（重拉无 runId 的持久化消息），
    // 第 1 轮历史已决/已中止审批卡必须被清理，绝不落入 orphanApprovals 堆积在对话底部。
    harness.emit("run-1", { ...base, seq: 3, type: "text_delta", stepIndex: 0, blockIndex: 0, delta: "第一轮完成" });
    harness.emit("run-1", {
      ...base,
      seq: 4,
      type: "run_finished",
      outcome: "completed",
      usage: { inputTokens: 10, outputTokens: 5 },
      finishedAtMs: now,
    });
    await screen.findByText("第一轮完成");

    await submitText(screen.getByLabelText("输入消息"), "第二轮普通问答");
    await waitFor(() => {
      expect(harness.channels.has("run-2")).toBe(true);
    });
    harness.emit("run-2", {
      sessionId: "s-one",
      runId: "run-2",
      seq: 0,
      type: "text_delta",
      stepIndex: 0,
      blockIndex: 0,
      delta: "第二轮回复",
    });
    harness.emit("run-2", {
      sessionId: "s-one",
      runId: "run-2",
      seq: 1,
      type: "run_finished",
      outcome: "completed",
      usage: { inputTokens: 8, outputTokens: 4 },
      finishedAtMs: now + 1000,
    });
    await screen.findByText("第二轮回复");

    await userEvent.setup({ delay: null }).click(
      within(document.querySelector("[data-session-id='s-two']") as HTMLElement).getByRole("button", {
        name: "对照会话",
      }),
    );
    await screen.findByText("对照历史消息");

    await userEvent.setup({ delay: null }).click(
      within(document.querySelector("[data-session-id='s-one']") as HTMLElement).getByRole("button", {
        name: "审批恢复会话",
      }),
    );
    await screen.findByText("第二轮回复");
    expect(document.querySelectorAll("[data-approval-card]")).toHaveLength(0);
  });

  it("空白新会话经目录选择器选定的工作区在取消或新建会话后仍可在同进程选择器列表中点选复用且不写 localStorage", async () => {
    const harness = setupDesktopMock({ platform: "windows", apiKeyConfigured: true });
    harness.dialogPaths.push("C:\\work\\ephemeral-dir");
    render(<App />);

    await screen.findByRole("heading", { level: 1, name: "开始新对话" });

    // 空白新会话下通过“打开文件夹...”选择目录（尚未建会话，不写 SQLite）。
    await userEvent.setup({ delay: null }).click(screen.getByRole("button", { name: "绑定会话工作区" }));
    await userEvent.setup({ delay: null }).click(screen.getByRole("button", { name: "打开文件夹..." }));
    expect(screen.getByRole("button", { name: "当前工作区：C:\\work\\ephemeral-dir" })).toBeInTheDocument();

    // 选回“不使用工作区”退回纯对话，再点击“新建会话”。
    await userEvent.setup({ delay: null }).click(screen.getByRole("button", { name: "当前工作区：C:\\work\\ephemeral-dir" }));
    await userEvent.setup({ delay: null }).click(screen.getByRole("button", { name: /不使用工作区/ }));
    expect(screen.getByRole("button", { name: "绑定会话工作区" })).toBeInTheDocument();

    await userEvent.setup({ delay: null }).click(screen.getByRole("button", { name: "新建会话" }));

    // 再次打开工作区选择器，本进程记忆的 ephemeral-dir 仍在可选列表中且可一键复用绑定。
    await userEvent.setup({ delay: null }).click(screen.getByRole("button", { name: "绑定会话工作区" }));
    const dialog = screen.getByRole("dialog", { name: "会话工作区" });
    expect(dialog).toHaveTextContent("C:\\work\\ephemeral-dir");
    await userEvent.setup({ delay: null }).click(within(dialog).getByRole("button", { name: /ephemeral-dir/ }));
    expect(screen.getByRole("button", { name: "当前工作区：C:\\work\\ephemeral-dir" })).toBeInTheDocument();

    // 严禁把工作区路径写入 localStorage。
    for (let i = 0; i < window.localStorage.length; i += 1) {
      const k = window.localStorage.key(i) ?? "";
      const v = window.localStorage.getItem(k) ?? "";
      expect(k).toBe(THEME_STORAGE_KEY);
      expect(v).not.toContain("ephemeral-dir");
    }
  });

  it("T-036 跨会话 approval_requested 不抢当前会话焦点，切回被手动收折的后台会话时穿透折叠并聚焦拒绝", async () => {
    const now = Date.now();
    const fgSession: SessionSummaryDto = {
      id: "sess-fg",
      title: "前台输入会话",
      model: "claude-sonnet-4-5",
      approvalMode: "auto_edit",
      createdAtMs: now - 10_000,
      updatedAtMs: now - 5_000,
      isActive: false,
    };
    const harness = setupDesktopMock({
      platform: "windows",
      apiKeyConfigured: true,
      initialSessions: [fgSession],
      initialMessages: {
        "sess-fg": [
          { id: "fg-u1", role: "user", content: "前台问题", createdAtMs: now - 9000 },
          {
            id: "fg-a1",
            role: "assistant",
            content: "前台回复",
            createdAtMs: now - 8000,
            status: "completed",
          },
        ],
      },
    });
    render(<App />);

    await screen.findByText("前台回复");
    await userEvent.setup({ delay: null }).click(screen.getByRole("button", { name: "新建会话" }));
    await submitText(screen.getByLabelText("输入消息"), "后台待审批任务");
    await waitFor(() => {
      expect(harness.channels.has("run-1")).toBe(true);
    });
    const base = { sessionId: "sess-1", runId: "run-1" };
    harness.emit("run-1", { ...base, seq: 0, type: "step_started", stepIndex: 0 });
    harness.emit("run-1", { ...base, seq: 1, type: "thinking_delta", stepIndex: 0, blockIndex: 0, delta: "检查文件" });

    // 先在后台会话切到按步视图并手动收折第 1 步与外层时间轴，再切去前台会话并聚焦输入框。
    await userEvent.setup({ delay: null }).click(screen.getByRole("button", { name: "切换为按步查看" }));
    await userEvent.setup({ delay: null }).click(screen.getByRole("button", { name: /^第 1 步/ }));
    const outerBeforeSwitch = within(screen.getByRole("status")).getByRole("button", { name: /正在思考/ });
    await userEvent.setup({ delay: null }).click(outerBeforeSwitch);
    expect(outerBeforeSwitch).toHaveAttribute("aria-expanded", "false");

    await userEvent.setup({ delay: null }).click(screen.getByRole("button", { name: "前台输入会话" }));
    await screen.findByText("前台回复");
    const composer = screen.getByLabelText("输入消息");
    await userEvent.setup({ delay: null }).click(composer);
    expect(composer).toHaveFocus();

    // 后台会话触发审批请求：不得抢走前台输入框焦点，也不得在前台渲染审批卡。
    harness.emit("run-1", {
      ...base,
      seq: 2,
      type: "tool_call_started",
      stepIndex: 0,
      toolUseId: "tu-cross",
      toolName: "exec",
      arguments: { command: "cargo test" },
    });
    harness.emit("run-1", {
      ...base,
      seq: 3,
      type: "approval_requested",
      stepIndex: 0,
      toolUseId: "tu-cross",
      toolName: "exec",
      arguments: { command: "cargo test" },
      reason: "需要审批终端命令",
      rememberOptions: [],
    });
    expect(composer).toHaveFocus();
    expect(document.querySelector('[data-approval-card="tu-cross"]')).toBeNull();

    // 切回后台会话：待审批卡穿透折叠并自动聚焦“拒绝”，仅汇总条显示唯一中性“等待审批”；切至按步视图可验步骤锁定态。
    await userEvent.setup({ delay: null }).click(screen.getByRole("button", { name: /^后台待审批任务/ }));
    const card = document.querySelector('[data-approval-card="tu-cross"]') as HTMLElement;
    expect(card).not.toBeNull();
    expect(within(card).getByRole("button", { name: "拒绝" })).toHaveFocus();
    const outerBtn = within(screen.getByRole("status")).getByRole("button", { name: /^等待审批/ });
    expect(outerBtn).toHaveAttribute("aria-expanded", "true");
    expect(outerBtn).toHaveAttribute("aria-disabled", "true");
    await userEvent.setup({ delay: null }).click(screen.getByRole("button", { name: "切换为按步查看" }));
    const step0 = document.querySelector('[data-timeline-step="run-1:step:0"]') as HTMLElement;
    expect(step0.querySelector('[data-approval-card="tu-cross"]')).not.toBeNull();
    const stepBtn = screen.getByRole("button", { name: /^第 1 步(?: \d+\.\ds)?$/ });
    expect(stepBtn).toHaveAttribute("aria-expanded", "true");
    expect(stepBtn).toHaveAttribute("aria-disabled", "true");
    expect(stepBtn).not.toHaveTextContent("等待审批");
    expect(stepBtn.querySelector(".animate-breathe")).toBeNull();
  });

  it("已有会话存在 INVALID_WORKSPACE 时重选工作区写盘失败，同步更新 workspaceError 与对话区错误并收口目录选择异常", async () => {
    const user = userEvent.setup({ delay: null });
    const harness = setupDesktopMock({
      initialSessions: [
        {
          id: "s-ws",
          title: "工作区会话",
          workspaceRoot: "/old/missing",
          approvalMode: "auto_edit",
          createdAtMs: 1000,
          updatedAtMs: 1000,
          isActive: false,
        },
      ],
      initialMessages: {
        "s-ws": [{ id: "m-ws", role: "user", content: "检查工程", createdAtMs: 1000 }],
      },
    });
    render(<App />);
    await screen.findByText("检查工程");

    // 1. 先在已有会话触发 INVALID_WORKSPACE。
    harness.failNextSend = {
      code: "INVALID_WORKSPACE",
      message: "原路径不存在",
      retryable: false,
    };
    await pasteInto(screen.getByLabelText("输入消息"), "读取 README");
    await user.click(screen.getByRole("button", { name: "发送" }));
    expect(await screen.findByRole("alert")).toHaveTextContent("工作区路径不可用：原路径不存在");

    // 2. 通过目录选择器重选工作区，但 set_session_workspace 拒绝：workspaceError 与对话区 alert 均须刷新为新错误。
    harness.dialogPaths.push("/bad/new-dir");
    harness.failNextWorkspace = {
      code: "INVALID_WORKSPACE",
      message: "新路径不可访问",
      retryable: false,
    };
    await user.click(screen.getByRole("button", { name: "当前工作区：/old/missing" }));
    const wsDialog1 = screen.getByRole("dialog", { name: "会话工作区" });
    await user.click(within(wsDialog1).getByRole("button", { name: "打开文件夹..." }));

    await waitFor(() => {
      expect(harness.workspaceInputs).toContainEqual({
        sessionId: "s-ws",
        workspaceRoot: "/bad/new-dir",
      });
      const alerts = screen.getAllByRole("alert").map((el) => el.textContent ?? "");
      expect(alerts.some((t) => t.includes("工作区路径不可用：新路径不可访问"))).toBe(true);
      expect(alerts.some((t) => t.includes("原路径不存在"))).toBe(false);
    });

    // 3. plugin:dialog|open 本身抛错时，workspaceError 准确展示异常提示。
    harness.failNextDialogOpen = {
      code: "INTERNAL_ERROR",
      message: "系统目录对话框不可用",
      retryable: true,
    };
    const wsDialog2 =
      screen.queryByRole("dialog", { name: "会话工作区" }) ??
      (await (async () => {
        await user.click(screen.getByRole("button", { name: "当前工作区：/old/missing" }));
        return screen.getByRole("dialog", { name: "会话工作区" });
      })());
    await user.click(within(wsDialog2).getByRole("button", { name: "打开文件夹..." }));
    await waitFor(() => {
      const alerts = screen.getAllByRole("alert").map((el) => el.textContent ?? "");
      expect(alerts.some((t) => t.includes("系统目录对话框不可用"))).toBe(true);
    });
  });
});
