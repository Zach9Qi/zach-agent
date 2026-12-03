import { fireEvent, render, screen, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { describe, expect, it, vi } from "vitest";

import type { ApprovalCardItem, ChatMessage, IpcError, RuntimeStatusDto } from "@/types/chat";

import { ChatWorkspace } from "./ChatWorkspace";

const readyStatus: RuntimeStatusDto = {
  platform: "windows",
  provider: "anthropic",
  model: "claude-sonnet-4-5",
  baseUrl: "https://api.anthropic.com",
  authMode: "api_key",
  apiKeyConfigured: true,
};

function renderWorkspace(overrides?: {
  isDesktop?: boolean;
  messages?: ChatMessage[];
  draft?: string;
  isStreaming?: boolean;
  chatError?: IpcError | null;
  workspaceRoot?: string | null;
  workspaceError?: IpcError | null;
  approvals?: readonly ApprovalCardItem[];
  onSend?: () => void;
  onStop?: () => void;
  onOpenSettings?: () => void;
  onPickWorkspace?: () => Promise<boolean>;
  onApplyWorkspacePath?: (path: string) => Promise<boolean>;
  onClearWorkspace?: () => Promise<boolean>;
  onResolveApproval?: (item: ApprovalCardItem, decision: "once" | "always" | "deny") => void;
}) {
  return render(
    <ChatWorkspace
      isDesktop={overrides?.isDesktop ?? true}
      runtimeStatus={readyStatus}
      runtimeLoading={false}
      runtimeError={null}
      messages={overrides?.messages ?? []}
      draft={overrides?.draft ?? "测试输入"}
      isStreaming={overrides?.isStreaming ?? false}
      chatError={overrides?.chatError ?? null}
      workspaceRoot={overrides?.workspaceRoot ?? null}
      workspaceError={overrides?.workspaceError ?? null}
      approvals={overrides?.approvals ?? []}
      onDraftChange={vi.fn()}
      onSend={overrides?.onSend ?? vi.fn()}
      onStop={overrides?.onStop ?? vi.fn()}
      onOpenSettings={overrides?.onOpenSettings ?? vi.fn()}
      {...(overrides?.onPickWorkspace ? { onPickWorkspace: overrides.onPickWorkspace } : {})}
      {...(overrides?.onApplyWorkspacePath
        ? { onApplyWorkspacePath: overrides.onApplyWorkspacePath }
        : {})}
      {...(overrides?.onClearWorkspace ? { onClearWorkspace: overrides.onClearWorkspace } : {})}
      {...(overrides?.onResolveApproval ? { onResolveApproval: overrides.onResolveApproval } : {})}
    />,
  );
}

describe("ChatWorkspace 键盘交互、流式状态与安全渲染", () => {
  it("Enter 发送，Shift+Enter 换行与 IME 输入法合成态（isComposing）不触发发送", () => {
    const onSend = vi.fn();
    renderWorkspace({ draft: "你好", onSend });

    const textarea = screen.getByLabelText("输入消息");

    // Shift+Enter 仅换行，不发送。
    fireEvent.keyDown(textarea, { key: "Enter", shiftKey: true });
    expect(onSend).not.toHaveBeenCalled();

    // 中文输入法选词合成态按 Enter 不误发送。
    const composingEvent = new KeyboardEvent("keydown", {
      key: "Enter",
      bubbles: true,
      cancelable: true,
    });
    Object.defineProperty(composingEvent, "isComposing", { value: true });
    fireEvent(textarea, composingEvent);
    expect(onSend).not.toHaveBeenCalled();

    // 非合成态单独按 Enter 正常触发发送。
    fireEvent.keyDown(textarea, { key: "Enter" });
    expect(onSend).toHaveBeenCalledOnce();
  });

  it("流式生成中在输入框按 Escape 触发 onStop 并阻止冒泡重复触发", () => {
    const onStop = vi.fn();
    const parentKeyDown = vi.fn();
    render(
      <div onKeyDown={parentKeyDown}>
        <ChatWorkspace
          isDesktop
          runtimeStatus={readyStatus}
          runtimeLoading={false}
          runtimeError={null}
          messages={[]}
          draft=""
          isStreaming
          chatError={null}
          onDraftChange={vi.fn()}
          onSend={vi.fn()}
          onStop={onStop}
          onOpenSettings={vi.fn()}
        />
      </div>,
    );

    fireEvent.keyDown(screen.getByLabelText("输入消息"), { key: "Escape" });
    expect(onStop).toHaveBeenCalledOnce();
    expect(parentKeyDown).not.toHaveBeenCalled();
  });

  it("thinking 态展示“正在思考”，正文到达后切为“正在生成”，并渲染 max_steps_exceeded 与空内容 failed 提示", () => {
    const { rerender } = renderWorkspace({
      isStreaming: true,
      messages: [
        {
          id: "a-1",
          role: "assistant",
          content: "",
          status: "streaming",
          isThinking: true,
        },
      ],
    });

    expect(screen.getByRole("status")).toHaveTextContent("正在思考");

    rerender(
      <ChatWorkspace
        isDesktop
        runtimeStatus={readyStatus}
        runtimeLoading={false}
        runtimeError={null}
        messages={[
          {
            id: "a-1",
            role: "assistant",
            content: "第一段\n折行内容\n\n<img src=x onerror=alert(1)>",
            status: "streaming",
            isThinking: false,
          },
          {
            id: "a-2",
            role: "assistant",
            content: "达到上限",
            status: "max_steps_exceeded",
          },
          {
            id: "a-3",
            role: "assistant",
            content: "",
            status: "failed",
          },
        ]}
        draft=""
        isStreaming
        chatError={null}
        onDraftChange={vi.fn()}
        onSend={vi.fn()}
        onStop={vi.fn()}
        onOpenSettings={vi.fn()}
      />,
    );

    expect(screen.getByRole("status")).toHaveTextContent("正在生成");
    expect(screen.getByText("已达到单轮最大步数上限")).toBeInTheDocument();
    expect(screen.getByText("本次回复未完成")).toBeInTheDocument();
    // 按文本节点安全渲染，严禁插入原始 HTML 标签。
    expect(screen.getByText("<img src=x onerror=alert(1)>")).toBeInTheDocument();
    expect(document.querySelector("img")).toBeNull();
  });

  it("CREDENTIAL_ERROR 在触发区附近内联展示告警并提供前往设置入口", async () => {
    const onOpenSettings = vi.fn();
    renderWorkspace({
      chatError: {
        code: "CREDENTIAL_ERROR",
        message: "钥匙串访问被拒绝",
        retryable: false,
      },
      onOpenSettings,
    });

    const alert = screen.getByRole("alert");
    expect(alert).toHaveTextContent("系统钥匙串访问失败：钥匙串访问被拒绝");
    await userEvent.click(screen.getByRole("button", { name: "前往设置" }));
    expect(onOpenSettings).toHaveBeenCalledOnce();
  });

  it("带步骤的助手消息在正文上方渲染完成态汇总胶囊，无步骤的旧消息不渲染", () => {
    renderWorkspace({
      messages: [
        { id: "u1", role: "user", content: "读取配置" },
        {
          id: "a1",
          role: "assistant",
          content: "配置正常",
          status: "completed",
          usage: { inputTokens: 200, outputTokens: 50 },
          steps: [
            { id: "r:step:0", stepIndex: 0, durationMs: 1500, toolCalls: [], status: "completed" },
            { id: "r:step:1", stepIndex: 1, durationMs: 800, toolCalls: [], status: "completed" },
          ],
        },
        { id: "u2", role: "user", content: "旧会话问题" },
        { id: "a2", role: "assistant", content: "旧会话回复", status: "completed" },
      ],
    });

    const capsule = screen.getByRole("button", { name: /已完成 2 步 · 2\.3s · 250 tokens/ });
    const article = capsule.closest("article");
    expect(article).not.toBeNull();
    const paragraph = screen.getByText("配置正常");
    // 胶囊紧贴正文上方：DOM 顺序在正文段落之前。
    expect(capsule.compareDocumentPosition(paragraph) & Node.DOCUMENT_POSITION_FOLLOWING).toBeTruthy();
    expect(screen.getAllByRole("button", { name: /已完成/ })).toHaveLength(1);
  });

  it("流式中有步骤时由胶囊承接运行态，不再重复渲染底部状态行；工具在跑时展示实时动作", () => {
    renderWorkspace({
      isStreaming: true,
      messages: [
        { id: "u1", role: "user", content: "读一下" },
        {
          id: "a1",
          role: "assistant",
          content: "",
          status: "streaming",
          steps: [
            {
              id: "r:step:0",
              stepIndex: 0,
              hasRedactedThinking: true,
              toolCalls: [
                {
                  toolUseId: "t1",
                  toolName: "read_file",
                  arguments: { path: "README.md" },
                  status: "running",
                },
              ],
              status: "running",
            },
          ],
        },
      ],
    });

    const statuses = screen.getAllByRole("status");
    expect(statuses).toHaveLength(1);
    expect(statuses[0]).toHaveTextContent("正在执行 read_file README.md");
    // 胶囊按钮必须有可访问名称（status 角色放在按钮外层，不吞掉按钮名）。
    expect(within(statuses[0] as HTMLElement).getByRole("button", { name: /正在执行 read_file/ })).toHaveClass(
      "h-8",
    );
  });

  it("仅凭 error.code === INVALID_WORKSPACE 渲染内联重选与解除绑定操作，不匹配中文文案", async () => {
    const onPickWorkspace = vi.fn(async () => true);
    const onClearWorkspace = vi.fn(async () => true);
    const { rerender } = renderWorkspace({
      chatError: {
        code: "INVALID_WORKSPACE",
        message: "目录已删除",
        retryable: false,
      },
      onPickWorkspace,
      onClearWorkspace,
    });

    const alert = screen.getByRole("alert");
    expect(alert).toHaveTextContent("工作区路径不可用：目录已删除");
    await userEvent.click(within(alert).getByRole("button", { name: "重选工作区" }));
    expect(onPickWorkspace).toHaveBeenCalledOnce();
    await userEvent.click(within(alert).getByRole("button", { name: "解除绑定" }));
    expect(onClearWorkspace).toHaveBeenCalledOnce();

    // 即使普通 INTERNAL_ERROR 文案含“工作区”，也绝不误渲染重选/解除绑定按钮。
    rerender(
      <ChatWorkspace
        isDesktop
        runtimeStatus={readyStatus}
        runtimeLoading={false}
        runtimeError={null}
        messages={[]}
        draft=""
        isStreaming={false}
        chatError={{ code: "INTERNAL_ERROR", message: "工作区日志写入失败", retryable: false }}
        onDraftChange={vi.fn()}
        onSend={vi.fn()}
        onStop={vi.fn()}
        onOpenSettings={vi.fn()}
        onPickWorkspace={onPickWorkspace}
        onClearWorkspace={onClearWorkspace}
      />,
    );
    expect(screen.queryByRole("button", { name: "重选工作区" })).toBeNull();
    expect(screen.queryByRole("button", { name: "解除绑定" })).toBeNull();
  });

  it("工作区触发器与浮层支持原生选择、手动绑定与解除绑定，运行态禁用且预览模式提示不可用", async () => {
    const onPickWorkspace = vi.fn(async () => true);
    const onApplyWorkspacePath = vi.fn(async () => true);
    const onClearWorkspace = vi.fn(async () => true);

    const { rerender } = renderWorkspace({
      workspaceRoot: "/repo/zach-agent",
      onPickWorkspace,
      onApplyWorkspacePath,
      onClearWorkspace,
    });

    const trigger = screen.getByRole("button", { name: "当前工作区：/repo/zach-agent" });
    expect(trigger).toHaveTextContent("zach-agent");
    await userEvent.click(trigger);

    const dialog = screen.getByRole("dialog", { name: "会话工作区" });
    expect(dialog).toHaveTextContent("/repo/zach-agent");

    const pathInput = within(dialog).getByLabelText("工作区目录路径");
    await userEvent.clear(pathInput);
    await userEvent.type(pathInput, "/repo/other");
    await userEvent.click(within(dialog).getByRole("button", { name: "绑定" }));
    expect(onApplyWorkspacePath).toHaveBeenCalledWith("/repo/other");

    await userEvent.click(trigger);
    await userEvent.click(screen.getByRole("button", { name: "选择本地文件夹" }));
    expect(onPickWorkspace).toHaveBeenCalledOnce();

    await userEvent.click(trigger);
    await userEvent.click(screen.getByRole("button", { name: "解除工作区绑定" }));
    expect(onClearWorkspace).toHaveBeenCalledOnce();

    // 浮层打开状态下切入流式运行态并随后恢复空闲，浮层必须保持关闭而不意外自动弹出。
    await userEvent.click(screen.getByRole("button", { name: "当前工作区：/repo/zach-agent" }));
    expect(screen.getByRole("dialog", { name: "会话工作区" })).toBeInTheDocument();
    rerender(
      <ChatWorkspace
        isDesktop
        runtimeStatus={readyStatus}
        runtimeLoading={false}
        runtimeError={null}
        messages={[]}
        draft=""
        isStreaming
        chatError={null}
        workspaceRoot="/repo/zach-agent"
        onDraftChange={vi.fn()}
        onSend={vi.fn()}
        onStop={vi.fn()}
        onOpenSettings={vi.fn()}
      />,
    );
    expect(screen.getByRole("button", { name: "当前工作区：/repo/zach-agent" })).toBeDisabled();
    expect(screen.queryByRole("dialog", { name: "会话工作区" })).toBeNull();

    rerender(
      <ChatWorkspace
        isDesktop
        runtimeStatus={readyStatus}
        runtimeLoading={false}
        runtimeError={null}
        messages={[]}
        draft=""
        isStreaming={false}
        chatError={null}
        workspaceRoot="/repo/zach-agent"
        onDraftChange={vi.fn()}
        onSend={vi.fn()}
        onStop={vi.fn()}
        onOpenSettings={vi.fn()}
      />,
    );
    expect(screen.queryByRole("dialog", { name: "会话工作区" })).toBeNull();

    // 浏览器预览模式打开弹层显示不可用提示且不提供桌面绑定按钮。
    rerender(
      <ChatWorkspace
        isDesktop={false}
        runtimeStatus={null}
        runtimeLoading={false}
        runtimeError={null}
        messages={[]}
        draft=""
        isStreaming={false}
        chatError={null}
        onDraftChange={vi.fn()}
        onSend={vi.fn()}
        onStop={vi.fn()}
        onOpenSettings={vi.fn()}
      />,
    );
    await userEvent.click(screen.getByRole("button", { name: "绑定会话工作区" }));
    const previewDialog = screen.getByRole("dialog", { name: "会话工作区" });
    expect(previewDialog).toHaveTextContent("当前为浏览器预览模式");
    expect(within(previewDialog).queryByRole("button", { name: "选择本地文件夹" })).toBeNull();
  });

  it("流内审批卡渲染在对应助手轮次内，且仅最新待审卡拿默认焦点", () => {
    renderWorkspace({
      isStreaming: true,
      messages: [
        { id: "u1", role: "user", content: "运行命令" },
        { id: "a1", role: "assistant", content: "", status: "streaming", runId: "run-1" },
      ],
      approvals: [
        {
          sessionId: "sess-1",
          runId: "run-1",
          stepIndex: 0,
          toolUseId: "tu-1",
          toolName: "terminal_exec",
          arguments: { command: "git status" },
          reason: "需确认",
          riskLevel: "medium",
          status: "pending",
        },
        {
          sessionId: "sess-1",
          runId: "run-1",
          stepIndex: 0,
          toolUseId: "tu-2",
          toolName: "file_read",
          arguments: { path: "/etc/hosts" },
          reason: "越界读取",
          riskLevel: "high",
          status: "pending",
        },
      ],
    });

    const article = screen.getByLabelText("对话记录").querySelector("article");
    expect(article).not.toBeNull();
    const denyButtons = within(article as HTMLElement).getAllByRole("button", { name: "拒绝" });
    expect(denyButtons).toHaveLength(2);
    expect(denyButtons[0]).not.toHaveFocus();
    expect(denyButtons[1]).toHaveFocus();
  });
});
