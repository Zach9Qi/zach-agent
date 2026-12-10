import { act, fireEvent, render, screen, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { describe, expect, it, vi } from "vitest";

import type { IpcError } from "@/types/ipc-common";
import type { ReasoningEffort, RuntimeStatusDto } from "@/types/ipc-provider";
import type { ApprovalCardItem, ChatMessage } from "@/types/ui-chat";

import { ChatWorkspace } from "./ChatWorkspace";

const UNIVERSAL_EFFORTS: ReasoningEffort[] = ["low", "medium", "high", "xhigh", "max"];

const readyStatus: RuntimeStatusDto = {
  platform: "windows",
  activeProfileId: "ant-main",
  activeModel: "claude-sonnet-4-5",
  reasoningEffort: null,
  supportedReasoningEfforts: UNIVERSAL_EFFORTS,
  maxSteps: null,
  providerPresets: [],
  favoriteModels: [],
  recentModels: [],
  profiles: [
    {
      id: "ant-main",
      name: "Anthropic 官方",
      preset: "anthropic",
      protocol: "anthropic_messages",
      baseUrl: "https://api.anthropic.com",
      maxOutputTokens: null,
      syncedModels: ["claude-sonnet-4-5"],
      customModels: ["claude-opus-4-1"],
      supportsModelListing: true,
      apiKeyConfigured: true,
    },
    {
      id: "chat-relay",
      name: "OpenAI Chat 网关",
      preset: "custom",
      protocol: "openai_chat_completions",
      baseUrl: "https://relay.example.com",
      custom: {
        protocol: "openai_chat_completions",
        baseUrl: "https://relay.example.com",
        includeUsage: true,
      },
      maxOutputTokens: null,
      syncedModels: ["deepseek-chat"],
      customModels: [],
      supportsModelListing: true,
      apiKeyConfigured: false,
    },
  ],
};

function renderWorkspace(overrides?: {
  isDesktop?: boolean;
  runtimeStatus?: RuntimeStatusDto | null;
  messages?: ChatMessage[];
  draft?: string;
  isStreaming?: boolean;
  chatError?: IpcError | null;
  workspaceRoot?: string | null;
  recentWorkspaces?: readonly string[];
  workspaceError?: IpcError | null;
  approvals?: readonly ApprovalCardItem[];
  onDraftChange?: (value: string) => void;
  onSend?: () => void;
  onStop?: () => void;
  onOpenSettings?: (tab?: "general" | "providers" | "security" | "about") => void;
  onSelectActiveModel?: (profileId: string, model: string) => Promise<void>;
  onSetReasoningEffort?: (effort: ReasoningEffort | null) => Promise<void>;
  onSetModelFavorite?: (profileId: string, model: string, favorite: boolean) => Promise<void>;
  onPickWorkspace?: () => Promise<boolean>;
  onSelectWorkspace?: (path: string) => Promise<boolean>;
  onClearWorkspace?: () => Promise<boolean>;
  onResolveApproval?: (item: ApprovalCardItem, decision: "once" | "always" | "deny") => void;
  rewindBusy?: boolean;
  onRequestRewind?: (message: ChatMessage) => void;
  focusComposerSignal?: number;
  showScrollToBottom?: boolean;
  onScrollToBottom?: () => void;
}) {
  return render(
    <ChatWorkspace
      isDesktop={overrides?.isDesktop ?? true}
      onOpenSettings={overrides?.onOpenSettings ?? vi.fn()}
      runtime={{
        status:
          overrides && "runtimeStatus" in overrides ? (overrides.runtimeStatus ?? null) : readyStatus,
        loading: false,
        error: null,
        ...(overrides?.onSelectActiveModel ? { onSelectModel: overrides.onSelectActiveModel } : {}),
        ...(overrides?.onSetReasoningEffort
          ? { onSetReasoningEffort: overrides.onSetReasoningEffort }
          : {}),
        ...(overrides?.onSetModelFavorite
          ? { onSetModelFavorite: overrides.onSetModelFavorite }
          : {}),
      }}
      conversation={{
        messages: overrides?.messages ?? [],
        draft: overrides?.draft ?? "测试输入",
        isStreaming: overrides?.isStreaming ?? false,
        error: overrides?.chatError ?? null,
        onDraftChange: overrides?.onDraftChange ?? vi.fn(),
        onSend: overrides?.onSend ?? vi.fn(),
        onStop: overrides?.onStop ?? vi.fn(),
        ...(overrides?.focusComposerSignal !== undefined
          ? { focusComposerSignal: overrides.focusComposerSignal }
          : {}),
      }}
      workspace={{
        root: overrides?.workspaceRoot ?? null,
        ...(overrides?.recentWorkspaces ? { recent: overrides.recentWorkspaces } : {}),
        error: overrides?.workspaceError ?? null,
        ...(overrides?.onPickWorkspace ? { onPick: overrides.onPickWorkspace } : {}),
        ...(overrides?.onSelectWorkspace ? { onSelect: overrides.onSelectWorkspace } : {}),
        ...(overrides?.onClearWorkspace ? { onClear: overrides.onClearWorkspace } : {}),
      }}
      approvals={{
        items: overrides?.approvals ?? [],
        ...(overrides?.onResolveApproval ? { onResolve: overrides.onResolveApproval } : {}),
      }}
      rewind={{
        ...(overrides?.rewindBusy !== undefined ? { busy: overrides.rewindBusy } : {}),
        ...(overrides?.onRequestRewind ? { onRequest: overrides.onRequestRewind } : {}),
      }}
      scroll={{
        ...(overrides?.showScrollToBottom !== undefined
          ? { showToBottom: overrides.showScrollToBottom }
          : {}),
        ...(overrides?.onScrollToBottom ? { onScrollToBottom: overrides.onScrollToBottom } : {}),
      }}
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
          onOpenSettings={vi.fn()}
          runtime={{
            status: readyStatus,
            loading: false,
            error: null,
          }}
          conversation={{
            messages: [],
            draft: "",
            isStreaming: true,
            error: null,
            onDraftChange: vi.fn(),
            onSend: vi.fn(),
            onStop,
          }}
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
        onOpenSettings={vi.fn()}
        runtime={{
          status: readyStatus,
          loading: false,
          error: null,
        }}
        conversation={{
          messages: [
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
                  ],
          draft: "",
          isStreaming: true,
          error: null,
          onDraftChange: vi.fn(),
          onSend: vi.fn(),
          onStop: vi.fn(),
        }}
      />,
    );

    expect(screen.getByRole("status")).toHaveTextContent("正在生成");
    expect(screen.getByText("已达到单轮最大步数上限")).toBeInTheDocument();
    expect(screen.getByText("本次回复未完成")).toBeInTheDocument();
    // 按文本节点安全渲染，严禁插入原始 HTML 标签。
    expect(screen.getByText("<img src=x onerror=alert(1)>")).toBeInTheDocument();
    expect(document.querySelector("img")).toBeNull();
  });

  it("用户消息不解析 Markdown（# x 原样显示、无 h1），助手消息按 Markdown 渲染", () => {
    renderWorkspace({
      messages: [
        { id: "u-md", role: "user", content: "# x\n\n- 项 **粗** `c`" },
        { id: "a-md", role: "assistant", content: "# 助手标题\n\n- 助手项", status: "completed" },
      ],
    });

    const user = document.querySelector('[data-message-role="user"]') as HTMLElement;
    expect(user.querySelector("h1, ul, li, strong, code")).toBeNull();
    expect(within(user).getByText("# x")).toBeInTheDocument();
    expect(within(user).getByText("- 项 **粗** `c`")).toBeInTheDocument();

    const assistant = document.querySelector('[data-message-role="assistant"]') as HTMLElement;
    expect(within(assistant).getByRole("heading", { level: 1, name: "助手标题" })).toBeInTheDocument();
    expect(within(assistant).getByRole("listitem")).toHaveTextContent("助手项");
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
            {
              id: "r:step:1",
              stepIndex: 1,
              durationMs: 800,
              text: "配置正常",
              toolCalls: [],
              status: "completed",
            },
          ],
        },
        { id: "u2", role: "user", content: "旧会话问题" },
        { id: "a2", role: "assistant", content: "旧会话回复", status: "completed" },
      ],
    });

    const capsule = screen.getByRole("button", { name: "已完成 2 步 2.3s ↑200 ↓50" });
    const article = capsule.closest("article");
    expect(article).not.toBeNull();
    const paragraph = screen.getByText("配置正常");
    // 胶囊紧贴正文上方：DOM 顺序在正文段落之前。
    expect(capsule.compareDocumentPosition(paragraph) & Node.DOCUMENT_POSITION_FOLLOWING).toBeTruthy();
    expect(screen.getAllByRole("button", { name: /已完成/ })).toHaveLength(1);
    expect(screen.getByText("旧会话回复")).toBeInTheDocument();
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
    expect(within(statuses[0] as HTMLElement).getByRole("button", { name: /正在执行 read_file/ })).toBeInTheDocument();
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
        onOpenSettings={vi.fn()}
        runtime={{
          status: readyStatus,
          loading: false,
          error: null,
        }}
        conversation={{
          messages: [],
          draft: "",
          isStreaming: false,
          error: { code: "INTERNAL_ERROR", message: "工作区日志写入失败", retryable: false },
          onDraftChange: vi.fn(),
          onSend: vi.fn(),
          onStop: vi.fn(),
        }}
        workspace={{
          onPick: onPickWorkspace,
          onClear: onClearWorkspace,
        }}
      />,
    );
    expect(screen.queryByRole("button", { name: "重选工作区" })).toBeNull();
    expect(screen.queryByRole("button", { name: "解除绑定" })).toBeNull();
  });

  it("工作区触发器与浮层仅支持选择（不使用工作区、历史工作区与打开文件夹），不提供手填输入框，运行态禁用且预览模式提示不可用", async () => {
    const onPickWorkspace = vi.fn(async () => true);
    const onSelectWorkspace = vi.fn(async () => true);
    const onClearWorkspace = vi.fn(async () => true);

    const { rerender } = renderWorkspace({
      workspaceRoot: "/repo/zach-agent",
      recentWorkspaces: ["/repo/zach-agent", "/repo/other-project"],
      onPickWorkspace,
      onSelectWorkspace,
      onClearWorkspace,
    });

    const trigger = screen.getByRole("button", { name: "当前工作区：/repo/zach-agent" });
    expect(trigger).toHaveTextContent("zach-agent");
    await userEvent.click(trigger);

    const dialog = screen.getByRole("dialog", { name: "会话工作区" });
    expect(dialog).toHaveTextContent("/repo/zach-agent");
    expect(dialog).toHaveTextContent("/repo/other-project");
    // 严格不提供手动路径输入框，防止随意输入无效路径。
    expect(within(dialog).queryByRole("textbox")).toBeNull();
    expect(within(dialog).queryByLabelText("工作区目录路径")).toBeNull();

    // 点选历史工作区切换。
    await userEvent.click(within(dialog).getByRole("button", { name: /other-project/ }));
    expect(onSelectWorkspace).toHaveBeenCalledWith("/repo/other-project");

    // 点击“打开文件夹...”调起系统原生目录选择器。
    await userEvent.click(trigger);
    await userEvent.click(screen.getByRole("button", { name: "打开文件夹..." }));
    expect(onPickWorkspace).toHaveBeenCalledOnce();

    // 选择“不使用工作区”解除绑定退回纯对话。
    await userEvent.click(trigger);
    await userEvent.click(screen.getByRole("button", { name: /不使用工作区/ }));
    expect(onClearWorkspace).toHaveBeenCalledOnce();

    // 浮层打开状态下切入流式运行态并随后恢复空闲，浮层必须保持关闭而不意外自动弹出。
    await userEvent.click(screen.getByRole("button", { name: "当前工作区：/repo/zach-agent" }));
    expect(screen.getByRole("dialog", { name: "会话工作区" })).toBeInTheDocument();
    rerender(
      <ChatWorkspace
        isDesktop
        onOpenSettings={vi.fn()}
        runtime={{
          status: readyStatus,
          loading: false,
          error: null,
        }}
        conversation={{
          messages: [],
          draft: "",
          isStreaming: true,
          error: null,
          onDraftChange: vi.fn(),
          onSend: vi.fn(),
          onStop: vi.fn(),
        }}
        workspace={{
          root: "/repo/zach-agent",
        }}
      />,
    );
    expect(screen.getByRole("button", { name: "当前工作区：/repo/zach-agent" })).toBeDisabled();
    expect(screen.queryByRole("dialog", { name: "会话工作区" })).toBeNull();

    rerender(
      <ChatWorkspace
        isDesktop
        onOpenSettings={vi.fn()}
        runtime={{
          status: readyStatus,
          loading: false,
          error: null,
        }}
        conversation={{
          messages: [],
          draft: "",
          isStreaming: false,
          error: null,
          onDraftChange: vi.fn(),
          onSend: vi.fn(),
          onStop: vi.fn(),
        }}
        workspace={{
          root: "/repo/zach-agent",
        }}
      />,
    );
    expect(screen.queryByRole("dialog", { name: "会话工作区" })).toBeNull();

    // 浏览器预览模式打开弹层显示不可用提示且不提供桌面绑定按钮。
    rerender(
      <ChatWorkspace
        isDesktop={false}
        onOpenSettings={vi.fn()}
        runtime={{
          status: null,
          loading: false,
          error: null,
        }}
        conversation={{
          messages: [],
          draft: "",
          isStreaming: false,
          error: null,
          onDraftChange: vi.fn(),
          onSend: vi.fn(),
          onStop: vi.fn(),
        }}
      />,
    );
    await userEvent.click(screen.getByRole("button", { name: "绑定会话工作区" }));
    const previewDialog = screen.getByRole("dialog", { name: "会话工作区" });
    expect(previewDialog).toHaveTextContent("当前为浏览器预览模式");
    expect(within(previewDialog).queryByRole("button", { name: "打开文件夹..." })).toBeNull();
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

  it("ModelSwitcher 左右分栏切换服务商与模型、捕获阶段 Escape 不误伤停止生成、支持直达设置与预览提示", async () => {
    const onSelectActiveModel = vi.fn().mockResolvedValue(undefined);
    const onOpenSettings = vi.fn();
    const onStop = vi.fn();

    const { rerender } = renderWorkspace({
      isStreaming: true,
      onSelectActiveModel,
      onOpenSettings,
      onStop,
    });

    const trigger = screen.getByRole("button", { name: "模型配置：claude-sonnet-4-5" });
    expect(trigger.querySelector('svg[data-provider-icon="anthropic"]')).not.toBeNull();
    await userEvent.click(trigger);

    const dialog = screen.getByRole("dialog", { name: "切换模型" });
    const nav = within(dialog).getByRole("navigation", { name: "模型分类与服务商" });
    expect(nav).toHaveTextContent("Anthropic 官方");
    expect(nav.querySelector('svg[data-provider-icon="anthropic"]')).not.toBeNull();
    expect(nav).toHaveTextContent("OpenAI Chat 网关");
    // 左侧服务商列表仅展示图标、名称与计数，不展示多余协议标签。
    expect(nav).not.toHaveTextContent("OpenAI Chat 网关 · OpenAI Chat");
    expect(nav.querySelector('svg[data-provider-icon="custom"]')).not.toBeNull();

    // 置顶顺序：收藏在最上方，最近使用紧邻收藏下方。
    const favTab = within(nav).getByRole("button", { name: /^收藏/ });
    const recentTab = within(nav).getByRole("button", { name: /^最近使用/ });
    expect(favTab.compareDocumentPosition(recentTab) & Node.DOCUMENT_POSITION_FOLLOWING).toBeTruthy();

    // 流式生成期间打开浮层按 Escape 仅关闭浮层，不误触 onStop。
    fireEvent.keyDown(window, { key: "Escape" });
    expect(screen.queryByRole("dialog", { name: "切换模型" })).toBeNull();
    expect(onStop).not.toHaveBeenCalled();

    // 重新打开：默认选中当前激活服务商，切到左侧另一个服务商并查看右侧未配密钥提示与模型。
    await userEvent.click(trigger);
    const reopenedDialog = screen.getByRole("dialog", { name: "切换模型" });
    const reopenedNav = within(reopenedDialog).getByRole("navigation", {
      name: "模型分类与服务商",
    });
    const antTab = within(reopenedNav).getByRole("button", { name: /Anthropic 官方/ });
    const relayTab = within(reopenedNav).getByRole("button", { name: /OpenAI Chat 网关/ });
    expect(antTab).toHaveAttribute("aria-pressed", "true");
    expect(relayTab).toHaveAttribute("aria-pressed", "false");
    expect(within(reopenedDialog).queryByRole("button", { name: "deepseek-chat" })).toBeNull();
    await userEvent.click(relayTab);
    expect(relayTab).toHaveAttribute("aria-pressed", "true");
    expect(within(reopenedDialog).getByText("未配密钥")).toBeInTheDocument();
    await userEvent.click(within(reopenedDialog).getByRole("button", { name: "deepseek-chat" }));
    expect(onSelectActiveModel).toHaveBeenCalledWith("chat-relay", "deepseek-chat");
    expect(screen.queryByRole("dialog", { name: "切换模型" })).toBeNull();

    // 点击顶栏轻图标入口直达设置页“模型广场”Tab。
    await userEvent.click(trigger);
    await userEvent.click(screen.getByRole("button", { name: "前往模型广场" }));
    expect(onOpenSettings).toHaveBeenCalledWith("providers");

    // 浏览器预览模式提示仅桌面端可用。
    rerender(
      <ChatWorkspace
        isDesktop={false}
        onOpenSettings={onOpenSettings}
        runtime={{
          status: null,
          loading: false,
          error: null,
        }}
        conversation={{
          messages: [],
          draft: "",
          isStreaming: false,
          error: null,
          onDraftChange: vi.fn(),
          onSend: vi.fn(),
          onStop: vi.fn(),
        }}
      />,
    );
    await userEvent.click(screen.getByRole("button", { name: "模型配置：模型（预览）" }));
    expect(screen.getByRole("dialog", { name: "切换模型" })).toHaveTextContent(
      "当前为浏览器预览模式，切换模型与同步配置仅在桌面应用中可用",
    );
  });

  it("ChatEmptyState 正确区分无连接配置、无可用模型与未配密钥三态且不硬编码 Anthropic", () => {
    const { rerender } = renderWorkspace({
      runtimeStatus: {
        platform: "windows",
        activeProfileId: null,
        activeModel: null,
        reasoningEffort: null,
        supportedReasoningEfforts: UNIVERSAL_EFFORTS,
        maxSteps: null,
        providerPresets: [],
        favoriteModels: [],
        recentModels: [],
        profiles: [],
      },
    });
    expect(screen.getByRole("heading", { level: 1, name: "尚未配置模型连接" })).toBeInTheDocument();

    rerender(
      <ChatWorkspace
        isDesktop
        onOpenSettings={vi.fn()}
        runtime={{
          status: {
                    platform: "windows",
                    activeProfileId: "chat-relay",
                    activeModel: null,
                    reasoningEffort: null,
                    supportedReasoningEfforts: UNIVERSAL_EFFORTS,
                    maxSteps: null,
                    providerPresets: [],
                    favoriteModels: [],
                    recentModels: [],
                    profiles: [
                      {
                        id: "chat-relay",
                        name: "企业内部网关",
                        preset: "custom",
                        protocol: "openai_chat_completions",
                        baseUrl: "https://gw.internal",
                        custom: {
                          protocol: "openai_chat_completions",
                          baseUrl: "https://gw.internal",
                          includeUsage: true,
                        },
                        maxOutputTokens: null,
                        syncedModels: [],
                        customModels: [],
                        supportsModelListing: true,
                        apiKeyConfigured: true,
                      },
                    ],
                  },
          loading: false,
          error: null,
        }}
        conversation={{
          messages: [],
          draft: "",
          isStreaming: false,
          error: null,
          onDraftChange: vi.fn(),
          onSend: vi.fn(),
          onStop: vi.fn(),
        }}
      />,
    );
    expect(screen.getByRole("heading", { level: 1, name: "尚未选择可用模型" })).toBeInTheDocument();
    expect(screen.getByText(/请为「企业内部网关」同步或添加可用模型/)).toBeInTheDocument();

    rerender(
      <ChatWorkspace
        isDesktop
        onOpenSettings={vi.fn()}
        runtime={{
          status: {
                    platform: "windows",
                    activeProfileId: "chat-relay",
                    activeModel: "deepseek-chat",
                    reasoningEffort: null,
                    supportedReasoningEfforts: UNIVERSAL_EFFORTS,
                    maxSteps: null,
                    providerPresets: [],
                    favoriteModels: [],
                    recentModels: [],
                    profiles: [
                      {
                        id: "chat-relay",
                        name: "企业内部网关",
                        preset: "custom",
                        protocol: "openai_chat_completions",
                        baseUrl: "https://gw.internal",
                        custom: {
                          protocol: "openai_chat_completions",
                          baseUrl: "https://gw.internal",
                          includeUsage: true,
                        },
                        maxOutputTokens: null,
                        syncedModels: ["deepseek-chat"],
                        customModels: [],
                        supportsModelListing: true,
                        apiKeyConfigured: false,
                      },
                    ],
                  },
          loading: false,
          error: null,
        }}
        conversation={{
          messages: [],
          draft: "",
          isStreaming: false,
          error: null,
          onDraftChange: vi.fn(),
          onSend: vi.fn(),
          onStop: vi.fn(),
        }}
      />,
    );
    expect(screen.getByRole("heading", { level: 1, name: "尚未配置 API 密钥" })).toBeInTheDocument();
    expect(screen.getByText(/企业内部网关/)).toBeInTheDocument();
    expect(screen.queryByText(/Anthropic/)).toBeNull();

    // 就绪空态仅保留标题，不渲染多余副标题，且输入框占位简洁。
    rerender(
      <ChatWorkspace
        isDesktop
        onOpenSettings={vi.fn()}
        runtime={{
          status: readyStatus,
          loading: false,
          error: null,
        }}
        conversation={{
          messages: [],
          draft: "",
          isStreaming: false,
          error: null,
          onDraftChange: vi.fn(),
          onSend: vi.fn(),
          onStop: vi.fn(),
        }}
      />,
    );
    expect(screen.getByRole("heading", { level: 1, name: "开始新对话" })).toBeInTheDocument();
    expect(screen.queryByText(/在下方输入问题开始对话/)).toBeNull();
    expect(screen.getByLabelText("输入消息")).toHaveAttribute("placeholder", "输入消息…");
  });

  it("ModelSwitcher 全局思考开关与跨协议通用档位保活浮层、记忆上次档位、失败回退且 Esc 不触发停止生成", async () => {
    const user = userEvent.setup();
    let currentStatus: RuntimeStatusDto = structuredClone(readyStatus);
    const onSelectActiveModel = vi.fn().mockResolvedValue(undefined);
    const onStop = vi.fn();
    let failNext = false;

    const rerenderHolder: { current: ((ui: React.ReactElement) => void) | null } = {
      current: null,
    };
    const onSetReasoningEffort = vi.fn(async (effort: ReasoningEffort | null) => {
      if (failNext) {
        failNext = false;
        throw {
          code: "INVALID_INPUT",
          message: "写入推理强度失败",
          retryable: false,
        };
      }
      currentStatus = {
        ...currentStatus,
        reasoningEffort: effort,
      };
      rerenderHolder.current?.(
        <ChatWorkspace
          isDesktop
          onOpenSettings={vi.fn()}
          runtime={{
            status: currentStatus,
            loading: false,
            error: null,
            onSelectModel: onSelectActiveModel,
            onSetReasoningEffort,
          }}
          conversation={{
            messages: [],
            draft: "",
            isStreaming: true,
            error: null,
            onDraftChange: vi.fn(),
            onSend: vi.fn(),
            onStop,
          }}
        />,
      );
    });

    const rendered = render(
      <ChatWorkspace
        isDesktop
        onOpenSettings={vi.fn()}
        runtime={{
          status: currentStatus,
          loading: false,
          error: null,
          onSelectModel: onSelectActiveModel,
          onSetReasoningEffort,
        }}
        conversation={{
          messages: [],
          draft: "",
          isStreaming: true,
          error: null,
          onDraftChange: vi.fn(),
          onSend: vi.fn(),
          onStop,
        }}
      />,
    );
    rerenderHolder.current = rendered.rerender;

    // 默认思考开关关闭：无逐模型推理强度按钮，也不显示档位分段控件。
    await user.click(screen.getByRole("button", { name: "模型配置：claude-sonnet-4-5" }));
    const dialog = screen.getByRole("dialog", { name: "切换模型" });
    expect(within(dialog).queryByRole("button", { name: /设置 .* 推理强度/ })).toBeNull();
    const thinkingSwitch = within(dialog).getByRole("switch", { name: "思考" });
    expect(thinkingSwitch).toHaveAttribute("aria-checked", "false");
    expect(within(dialog).queryByRole("radiogroup", { name: "思考强度" })).toBeNull();

    // 打开全局思考开关：默认切至“中”，展开跨协议 5 档（低/中/高/极高/最高），浮层保持打开且不切换激活模型。
    await user.click(thinkingSwitch);
    expect(onSetReasoningEffort).toHaveBeenCalledWith("medium");
    expect(onSelectActiveModel).not.toHaveBeenCalled();
    expect(screen.getByRole("dialog", { name: "切换模型" })).toBeInTheDocument();
    const effortGroup = within(dialog).getByRole("radiogroup", { name: "思考强度" });
    expect(
      within(effortGroup)
        .getAllByRole("radio")
        .map((node) => node.textContent),
    ).toEqual(["低", "中", "高", "极高", "最高"]);
    expect(within(effortGroup).getByRole("radio", { name: "中" })).toHaveAttribute(
      "aria-checked",
      "true",
    );
    expect(screen.getByRole("button", { name: "模型配置：claude-sonnet-4-5 · 中" })).toBeVisible();

    // 切换为“高”并验证失败回退与就地告警。
    await user.click(within(effortGroup).getByRole("radio", { name: "高" }));
    expect(onSetReasoningEffort).toHaveBeenLastCalledWith("high");
    expect(within(effortGroup).getByRole("radio", { name: "高" })).toHaveAttribute(
      "aria-checked",
      "true",
    );
    expect(screen.getByRole("button", { name: "模型配置：claude-sonnet-4-5 · 高" })).toBeVisible();

    failNext = true;
    await user.click(within(effortGroup).getByRole("radio", { name: "极高" }));
    expect(await within(dialog).findByRole("alert")).toHaveTextContent("写入推理强度失败");
    expect(within(effortGroup).getByRole("radio", { name: "高" })).toHaveAttribute(
      "aria-checked",
      "true",
    );
    expect(within(effortGroup).getByRole("radio", { name: "极高" })).toHaveAttribute(
      "aria-checked",
      "false",
    );

    // 关闭开关清空为 null 并隐藏档位；再重新打开自动恢复上次选中的“高”。
    await user.click(thinkingSwitch);
    expect(onSetReasoningEffort).toHaveBeenLastCalledWith(null);
    expect(within(dialog).queryByRole("radiogroup", { name: "思考强度" })).toBeNull();
    expect(screen.getByRole("button", { name: "模型配置：claude-sonnet-4-5" })).toBeVisible();

    await user.click(thinkingSwitch);
    expect(onSetReasoningEffort).toHaveBeenLastCalledWith("high");
    expect(
      within(within(dialog).getByRole("radiogroup", { name: "思考强度" })).getByRole("radio", {
        name: "高",
      }),
    ).toHaveAttribute("aria-checked", "true");

    // 按 Escape 关闭整个浮层且不误触停止生成。
    await user.keyboard("{Escape}");
    expect(screen.queryByRole("dialog", { name: "切换模型" })).toBeNull();
    expect(onStop).not.toHaveBeenCalled();
  });

  it("冷启动已持久化思考档位时关闭开关再重新开启仍恢复原档位", async () => {
    const user = userEvent.setup();
    let currentStatus: RuntimeStatusDto = {
      ...structuredClone(readyStatus),
      reasoningEffort: "xhigh",
    };
    const rerenderHolder: { current: ((ui: React.ReactElement) => void) | null } = {
      current: null,
    };
    const onSetReasoningEffort = vi.fn(async (effort: ReasoningEffort | null) => {
      currentStatus = {
        ...currentStatus,
        reasoningEffort: effort,
      };
      rerenderHolder.current?.(
        <ChatWorkspace
          isDesktop
          onOpenSettings={vi.fn()}
          runtime={{
            status: currentStatus,
            loading: false,
            error: null,
            onSelectModel: vi.fn().mockResolvedValue(undefined),
            onSetReasoningEffort,
          }}
          conversation={{
            messages: [],
            draft: "",
            isStreaming: false,
            error: null,
            onDraftChange: vi.fn(),
            onSend: vi.fn(),
            onStop: vi.fn(),
          }}
        />,
      );
    });

    const rendered = render(
      <ChatWorkspace
        isDesktop
        onOpenSettings={vi.fn()}
        runtime={{
          status: currentStatus,
          loading: false,
          error: null,
          onSelectModel: vi.fn().mockResolvedValue(undefined),
          onSetReasoningEffort,
        }}
        conversation={{
          messages: [],
          draft: "",
          isStreaming: false,
          error: null,
          onDraftChange: vi.fn(),
          onSend: vi.fn(),
          onStop: vi.fn(),
        }}
      />,
    );
    rerenderHolder.current = rendered.rerender;

    await user.click(screen.getByRole("button", { name: "模型配置：claude-sonnet-4-5 · 极高" }));
    const dialog = screen.getByRole("dialog", { name: "切换模型" });
    const thinkingSwitch = within(dialog).getByRole("switch", { name: "思考" });
    expect(thinkingSwitch).toHaveAttribute("aria-checked", "true");

    // 未点选过任何具体档位：先关为 null，再开启应恢复冷启动持久化档位 "xhigh" 而非默认 "medium"。
    await user.click(thinkingSwitch);
    expect(onSetReasoningEffort).toHaveBeenLastCalledWith(null);
    await user.click(thinkingSwitch);
    expect(onSetReasoningEffort).toHaveBeenLastCalledWith("xhigh");
  });

  it("ModelSwitcher 支持全局搜索、左右栏独立搜索、收藏与最近使用置顶标签及 Escape 分层清空", async () => {
    const user = userEvent.setup();
    let currentStatus: RuntimeStatusDto = {
      ...structuredClone(readyStatus),
      recentModels: [
        { profileId: "chat-relay", model: "deepseek-chat" },
        { profileId: "ant-main", model: "claude-sonnet-4-5" },
      ],
    };
    const onSelectActiveModel = vi.fn().mockResolvedValue(undefined);
    const onStop = vi.fn();
    let failNextFavorite = false;

    const rerenderHolder: { current: ((ui: React.ReactElement) => void) | null } = {
      current: null,
    };
    const onSetModelFavorite = vi.fn(
      async (profileId: string, model: string, favorite: boolean) => {
        if (failNextFavorite) {
          failNextFavorite = false;
          throw {
            code: "INVALID_INPUT",
            message: "写入收藏状态失败",
            retryable: false,
          };
        }
        currentStatus = {
          ...currentStatus,
          favoriteModels: favorite
            ? [...currentStatus.favoriteModels, { profileId, model }]
            : currentStatus.favoriteModels.filter(
                (item) => !(item.profileId === profileId && item.model === model),
              ),
        };
        rerenderHolder.current?.(
          <ChatWorkspace
            isDesktop
            onOpenSettings={vi.fn()}
            runtime={{
              status: currentStatus,
              loading: false,
              error: null,
              onSelectModel: onSelectActiveModel,
              onSetModelFavorite,
            }}
            conversation={{
              messages: [],
              draft: "",
              isStreaming: true,
              error: null,
              onDraftChange: vi.fn(),
              onSend: vi.fn(),
              onStop,
            }}
          />,
        );
      },
    );

    const rendered = render(
      <ChatWorkspace
        isDesktop
        onOpenSettings={vi.fn()}
        runtime={{
          status: currentStatus,
          loading: false,
          error: null,
          onSelectModel: onSelectActiveModel,
          onSetModelFavorite,
        }}
        conversation={{
          messages: [],
          draft: "",
          isStreaming: true,
          error: null,
          onDraftChange: vi.fn(),
          onSend: vi.fn(),
          onStop,
        }}
      />,
    );
    rerenderHolder.current = rendered.rerender;

    const trigger = screen.getByRole("button", { name: "模型配置：claude-sonnet-4-5" });
    await user.click(trigger);

    const dialog = screen.getByRole("dialog", { name: "切换模型" });
    const globalSearch = within(dialog).getByRole("searchbox", { name: "全局搜索所有模型" });
    const providerSearch = within(dialog).getByRole("searchbox", { name: "搜索服务商" });
    const localSearch = within(dialog).getByRole("searchbox", { name: "搜索当前列表模型" });
    expect(globalSearch).toHaveFocus();

    // 1. 左侧独立筛选服务商：不影响置顶“收藏”与“最近使用”，右侧仍可独立筛选当前服务商内部模型。
    await user.type(providerSearch, "网关");
    const nav = within(dialog).getByRole("navigation", { name: "模型分类与服务商" });
    expect(within(nav).getByRole("button", { name: /^收藏/ })).toBeVisible();
    expect(within(nav).getByRole("button", { name: /^最近使用/ })).toBeVisible();
    expect(within(nav).getByRole("button", { name: /OpenAI Chat 网关/ })).toBeVisible();
    expect(within(nav).queryByRole("button", { name: /Anthropic 官方/ })).toBeNull();
    // 左侧搜索框有词按 Escape 先清空左侧搜索词，不关浮层不误触 onStop。
    await user.keyboard("{Escape}");
    expect(providerSearch).toHaveValue("");
    expect(within(nav).getByRole("button", { name: /Anthropic 官方/ })).toBeVisible();

    // 2. 右侧独立筛选当前服务商内部模型，并支持点星标收藏 + 失败回滚提示。
    await user.click(localSearch);
    await user.type(localSearch, "opus");
    expect(within(dialog).getByRole("button", { name: "claude-opus-4-1" })).toBeVisible();
    expect(within(dialog).queryByRole("button", { name: "claude-sonnet-4-5" })).toBeNull();
    await user.click(within(dialog).getByRole("button", { name: "收藏 claude-opus-4-1" }));
    expect(onSetModelFavorite).toHaveBeenCalledWith("ant-main", "claude-opus-4-1", true);
    expect(within(dialog).getByRole("button", { name: "取消收藏 claude-opus-4-1" })).toHaveAttribute(
      "aria-pressed",
      "true",
    );

    failNextFavorite = true;
    await user.click(within(dialog).getByRole("button", { name: "取消收藏 claude-opus-4-1" }));
    expect(await within(dialog).findByRole("alert")).toHaveTextContent("写入收藏状态失败");
    expect(within(dialog).getByRole("button", { name: "取消收藏 claude-opus-4-1" })).toHaveAttribute(
      "aria-pressed",
      "true",
    );

    // 3. 切到置顶“收藏”与下方“最近使用”标签，验证展示收藏模型、筛选期取消最后一个收藏自动清空局部搜索且不显示 0/0。
    await user.click(within(nav).getByRole("button", { name: /^收藏/ }));
    expect(within(dialog).getByRole("button", { name: /claude-opus-4-1.*Anthropic 官方/ })).toBeVisible();
    const favLocalSearch = within(dialog).getByRole("searchbox", { name: "搜索当前列表模型" });
    expect(favLocalSearch).toHaveValue("");
    await user.type(favLocalSearch, "opus");
    expect(within(dialog).getByText("1/1")).toBeVisible();
    await user.click(within(dialog).getByRole("button", { name: "取消收藏 claude-opus-4-1" }));
    expect(within(dialog).getByText("暂无收藏模型")).toBeVisible();
    expect(favLocalSearch).toBeDisabled();
    expect(favLocalSearch).toHaveValue("");
    expect(within(dialog).queryByText("0/0")).toBeNull();
    // 经全局搜索重新收藏另一模型并清空全局搜索后，收藏标签不被残留筛选词过滤。
    await user.click(globalSearch);
    await user.type(globalSearch, "deepseek");
    await user.click(within(dialog).getByRole("button", { name: "收藏 deepseek-chat" }));
    await user.clear(globalSearch);
    expect(within(dialog).getByRole("button", { name: /deepseek-chat.*OpenAI Chat 网关/ })).toBeVisible();

    await user.click(
      within(within(dialog).getByRole("navigation", { name: "模型分类与服务商" })).getByRole(
        "button",
        { name: /^最近使用/ },
      ),
    );
    const recentButtons = within(dialog)
      .getAllByRole("button")
      .filter((btn) => /deepseek-chat|claude-sonnet-4-5/.test(btn.textContent ?? ""));
    expect(recentButtons[0]).toHaveTextContent("deepseek-chat");
    expect(recentButtons[0]).toHaveTextContent("OpenAI Chat 网关");

    // 4. 顶部全局搜索跨服务商匹配所有模型，无结果时可一键清空，Escape 先清搜索再关浮层并回焦。
    await user.click(globalSearch);
    await user.type(globalSearch, "deepseek");
    expect(within(dialog).getByText("全局搜索结果")).toBeVisible();
    expect(within(dialog).getByRole("button", { name: "deepseek-chat" })).toBeVisible();

    await user.clear(globalSearch);
    await user.type(globalSearch, "no-such-model");
    expect(within(dialog).getByText("未找到匹配“no-such-model”的模型")).toBeVisible();
    await user.click(within(dialog).getByRole("button", { name: "清空筛选" }));
    expect(globalSearch).toHaveValue("");
    expect(within(dialog).getByRole("navigation", { name: "模型分类与服务商" })).toBeVisible();

    await user.click(globalSearch);
    await user.type(globalSearch, "opus");
    await user.keyboard("{Escape}");
    expect(globalSearch).toHaveValue("");
    expect(screen.getByRole("dialog", { name: "切换模型" })).toBeInTheDocument();
    expect(onStop).not.toHaveBeenCalled();

    await user.keyboard("{Escape}");
    expect(screen.queryByRole("dialog", { name: "切换模型" })).toBeNull();
    expect(trigger).toHaveFocus();
    expect(onStop).not.toHaveBeenCalled();
  });

  it("非空草稿且空闲时在 ModelSwitcher 搜索框按 Enter 不误触发消息发送", async () => {
    const user = userEvent.setup();
    const onSend = vi.fn();

    renderWorkspace({
      draft: "帮我检查这段代码",
      isStreaming: false,
      onSend,
    });

    await user.click(screen.getByRole("button", { name: "模型配置：claude-sonnet-4-5" }));
    const dialog = screen.getByRole("dialog", { name: "切换模型" });
    const globalSearch = within(dialog).getByRole("searchbox", { name: "全局搜索所有模型" });
    await user.type(globalSearch, "deepseek{Enter}");

    expect(onSend).not.toHaveBeenCalled();
    expect(screen.getByRole("dialog", { name: "切换模型" })).toBeInTheDocument();
    expect(within(dialog).getByRole("button", { name: "deepseek-chat" })).toBeVisible();
  });

  it("T-036 单步简单纯文本问答保留顶部单行指标条与底部干净正文，点开仅见模型/Token 详情不重复正文", async () => {
    renderWorkspace({
      messages: [
        { id: "u-simple", role: "user", content: "你好" },
        {
          id: "a-simple",
          role: "assistant",
          content: "你好，有什么可以帮你的？",
          status: "completed",
          usage: { inputTokens: 80, outputTokens: 40 },
          steps: [
            {
              id: "r-simple:step:0",
              stepIndex: 0,
              model: "claude-sonnet-4-5",
              durationMs: 800,
              stopReason: { kind: "end_turn" },
              usage: { inputTokens: 80, outputTokens: 40 },
              text: "你好，有什么可以帮你的？",
              toolCalls: [],
              status: "completed",
            },
          ],
        },
      ],
    });

    const summary = screen.getByRole("button", { name: "已完成 1 步 800ms ↑80 ↓40" });
    expect(summary).toHaveAttribute("aria-expanded", "false");
    expect(screen.getAllByText("你好，有什么可以帮你的？")).toHaveLength(1);

    await userEvent.click(summary);
    // 单步完成态点开外层即展开该步，仅见模型响应行，绝不重复渲染正文。
    expect(screen.getByRole("button", { name: "第 1 步 claude-sonnet-4-5 800ms ↑80 ↓40" })).toHaveAttribute(
      "aria-expanded",
      "true",
    );
    expect(screen.getByRole("button", { name: /模型响应 claude-sonnet-4-5/ })).toBeVisible();
    expect(screen.getAllByText("你好，有什么可以帮你的？")).toHaveLength(1);
  });

  it("T-038 流式审批挂起期间切至按步视图可查看 model_finished 刷新的上游模型、TTFT、tok/s 与 ↑/↓ Token", async () => {
    renderWorkspace({
      isStreaming: true,
      messages: [
        { id: "u-live", role: "user", content: "运行测试" },
        {
          id: "a-live",
          role: "assistant",
          content: "",
          status: "streaming",
          runId: "run-live-metrics",
          steps: [
            {
              id: "run-live-metrics:step:0",
              stepIndex: 0,
              model: "claude-sonnet-4-5-20250929",
              firstTokenMs: 320,
              modelDurationMs: 1320,
              usage: { inputTokens: 1500, outputTokens: 80 },
              stopReason: { kind: "tool_use" },
              toolCalls: [
                {
                  toolUseId: "tu-approval",
                  toolName: "terminal_exec",
                  arguments: { command: "cargo test" },
                  status: "running",
                },
              ],
              status: "running",
            },
          ],
        },
      ],
      approvals: [
        {
          sessionId: "sess-1",
          runId: "run-live-metrics",
          stepIndex: 0,
          toolUseId: "tu-approval",
          toolName: "terminal_exec",
          arguments: { command: "cargo test" },
          reason: "执行测试命令需确认",
          riskLevel: "medium",
          status: "pending",
        },
      ],
    });

    expect(screen.getByRole("status")).toHaveTextContent("等待审批");
    // 运行中默认过程叙事流：审批卡直接可见且聚焦“拒绝”，输入舱切为审批等待态。
    expect(screen.getByRole("button", { name: "拒绝" })).toHaveFocus();
    expect(screen.getByLabelText("输入消息")).toHaveAttribute("placeholder", "请先处理上方审批请求");
    expect(screen.getByRole("button", { name: "停止生成" })).toBeEnabled();

    // 审批挂起期间允许通过顶部轻量切换按钮切入按步视图核查模型与指标，且切换后审批卡仍锁定展开并聚焦“拒绝”。
    await userEvent.click(screen.getByRole("button", { name: "切换为按步查看" }));
    const stepButton = screen.getByRole("button", {
      name: "第 1 步 claude-sonnet-4-5-20250929 首字 320ms 80.0 tok/s ↑1.5k ↓80",
    });
    expect(stepButton).toBeVisible();
    expect(stepButton).toHaveAttribute("aria-disabled", "true");
    expect(stepButton.querySelector(".animate-breathe")).toBeNull();
    expect(screen.getByRole("button", { name: "拒绝" })).toHaveFocus();
  });

  it("T-040 流式无步骤与首字前阶段显示“等待模型响应”，存在 Anthropic liveUsage 仅显示上行无 ↓0", () => {
    const { rerender } = renderWorkspace({
      isStreaming: true,
      messages: [
        { id: "u-wait", role: "user", content: "分析项目" },
        { id: "a-wait", role: "assistant", content: "", status: "streaming", isThinking: false },
      ],
    });
    expect(screen.getByRole("status")).toHaveTextContent("等待模型响应");

    rerender(
      <ChatWorkspace
        isDesktop
        onOpenSettings={vi.fn()}
        runtime={{
          status: readyStatus,
          loading: false,
          error: null,
        }}
        conversation={{
          messages: [
                    { id: "u-wait", role: "user", content: "分析项目" },
                    {
                      id: "a-wait",
                      role: "assistant",
                      content: "",
                      status: "streaming",
                      runId: "run-w",
                      steps: [
                        {
                          id: "run-w:step:0",
                          stepIndex: 0,
                          model: "claude-sonnet-4-5-20250929",
                          startedAtMs: Date.now(),
                          liveUsage: { inputTokens: 1500, cacheReadTokens: 1000 },
                          toolCalls: [],
                          status: "running",
                        },
                      ],
                    },
                  ],
          draft: "",
          isStreaming: true,
          error: null,
          onDraftChange: vi.fn(),
          onSend: vi.fn(),
          onStop: vi.fn(),
        }}
      />,
    );
    const status = screen.getByRole("status");
    expect(status).toHaveTextContent("等待模型响应");
    expect(status).toHaveTextContent("↑1.5k");
    expect(status.querySelector('[data-token-direction="output"]')).toBeNull();
  });

  it("T-036 审批卡按 (runId, stepIndex) 精确归步嵌入、绝不跨 runId 错绑，无匹配步走同轮兜底，跨轮走 orphanApprovals", async () => {
    renderWorkspace({
      isStreaming: true,
      messages: [
        { id: "u-app", role: "user", content: "执行多步检查" },
        {
          id: "a-app",
          role: "assistant",
          content: "",
          status: "streaming",
          runId: "run-2",
          steps: [
            // 同回合旧运行残留步骤 run-1:step:0，绝不得吸附 run-2 的 stepIndex=0 审批卡。
            { id: "run-1:step:0", stepIndex: 0, toolCalls: [], status: "failed", error: "首次失败" },
            {
              id: "run-2:step:1",
              stepIndex: 1,
              toolCalls: [
                {
                  toolUseId: "tu-in-step",
                  toolName: "terminal_exec",
                  arguments: { command: "cargo test" },
                  status: "running",
                },
              ],
              status: "running",
            },
          ],
        },
      ],
      approvals: [
        {
          sessionId: "sess-1",
          runId: "run-2",
          stepIndex: 1,
          toolUseId: "tu-in-step",
          toolName: "terminal_exec",
          arguments: { command: "cargo test" },
          reason: "步骤内审批",
          riskLevel: "medium",
          status: "pending",
        },
        {
          sessionId: "sess-1",
          runId: "run-2",
          stepIndex: 0,
          toolUseId: "tu-turn-fallback",
          toolName: "file_read",
          arguments: { path: "/etc/hosts" },
          reason: "同轮尚未建步兜底",
          riskLevel: "high",
          status: "pending",
        },
        {
          sessionId: "sess-1",
          runId: "run-orphan",
          stepIndex: 0,
          toolUseId: "tu-orphan",
          toolName: "file_write",
          arguments: { path: "/tmp/a.txt" },
          reason: "跨轮孤立审批",
          riskLevel: "high",
          status: "pending",
        },
      ],
    });

    // 同轮无匹配步审批卡落在同 article 内、但在 StepTimeline 外；跨轮卡落在 article 外的 orphanApprovals。
    const article = document.querySelector('[data-message-role="assistant"]') as HTMLElement;
    const turnFallbackCard = article.querySelector('[data-approval-card="tu-turn-fallback"]') as HTMLElement;
    expect(turnFallbackCard).not.toBeNull();
    expect(turnFallbackCard.closest("[data-step-timeline]")).toBeNull();
    expect(within(turnFallbackCard).queryByRole("button", { name: "本会话始终允许" })).toBeNull();

    const orphanCard = document.querySelector('[data-approval-card="tu-orphan"]') as HTMLElement;
    expect(orphanCard).not.toBeNull();
    expect(orphanCard.closest('[data-message-role="assistant"]')).toBeNull();
    // 全局多卡并存时，仅最新一张 pending 卡（orphanCard）获得默认焦点“拒绝”。
    expect(within(orphanCard).getByRole("button", { name: "拒绝" })).toHaveFocus();
    // 默认过程叙事流中 tu-in-step 紧贴工具行在时间轴内渲染。
    expect(
      article.querySelector('[data-step-timeline] [data-approval-card="tu-in-step"]'),
    ).not.toBeNull();

    // 切入按步视图进一步验证精确归步：run-2:step:1 吸附 tu-in-step，run-1:step:0 绝不吸附 run-2 的 step 0 卡。
    await userEvent.click(screen.getByRole("button", { name: "切换为按步查看" }));
    const stepOld = document.querySelector('[data-timeline-step="run-1:step:0"]') as HTMLElement;
    const stepNew = document.querySelector('[data-timeline-step="run-2:step:1"]') as HTMLElement;
    expect(stepNew.querySelector('[data-approval-card="tu-in-step"]')).not.toBeNull();
    expect(stepOld.querySelector('[data-approval-card="tu-turn-fallback"]')).toBeNull();
    expect(within(stepNew).getByRole("button", { name: "拒绝" })).not.toHaveFocus();
  });

  it("T-036/T-052 历史 max_steps_exceeded（全部步骤均为 completed）透传 status 保持外层与全部步展开且不铺底", () => {
    renderWorkspace({
      messages: [
        { id: "u-max", role: "user", content: "循环排查" },
        {
          id: "a-max",
          role: "assistant",
          content: "步 1 文本\n\n步 2 文本\n\n步 3 末步文本",
          status: "max_steps_exceeded",
          steps: [
            {
              id: "r-max:step:0",
              stepIndex: 0,
              text: "步 1 文本",
              toolCalls: [{ toolUseId: "t0", toolName: "file_read", arguments: { path: "a.rs" }, status: "completed" }],
              status: "completed",
            },
            {
              id: "r-max:step:1",
              stepIndex: 1,
              text: "步 2 文本",
              toolCalls: [
                {
                  toolUseId: "t1",
                  toolName: "terminal_exec",
                  arguments: { command: "cargo test" },
                  output: { content: [{ type: "text", text: "exit_code: 1" }], isError: true },
                  status: "error",
                },
              ],
              status: "completed",
            },
            {
              id: "r-max:step:2",
              stepIndex: 2,
              text: "步 3 末步文本",
              toolCalls: [],
              status: "completed",
            },
          ],
        },
      ],
    });

    // 若 ChatWorkspace 未透传 status={message.status}，StepTimeline 会误按全 completed 步骤收折。
    expect(screen.getByRole("button", { name: /^已达步数上限 3 步/ })).toHaveAttribute("aria-expanded", "true");
    // T-052：终态按步回溯视图展开外层时全部步骤默认展开。
    expect(screen.getByRole("button", { name: "第 1 步" })).toHaveAttribute("aria-expanded", "true");
    expect(screen.getByRole("button", { name: "第 2 步" })).toHaveAttribute("aria-expanded", "true");
    expect(screen.getByRole("button", { name: "第 3 步" })).toHaveAttribute("aria-expanded", "true");
    // 末步正文保留在时间轴第 3 步内，不得作为底部最终答复铺出。
    const step3Text = screen.getByText("步 3 末步文本");
    expect(step3Text.closest('[data-timeline-step="r-max:step:2"]')).not.toBeNull();
    expect(screen.getByText("已达到单轮最大步数上限")).toBeVisible();
  });

  it("T-043 在底部或空会话时不渲染回到底部按钮", () => {
    const messages: ChatMessage[] = [{ id: "u-1", role: "user", content: "你好" }];
    const { rerender } = renderWorkspace({ messages, showScrollToBottom: false });
    expect(screen.queryByRole("button", { name: /回到底部/ })).toBeNull();

    // 空会话即使传入 showScrollToBottom 也不渲染按钮。
    rerender(
      <ChatWorkspace
        isDesktop
        onOpenSettings={vi.fn()}
        runtime={{
          status: readyStatus,
          loading: false,
          error: null,
        }}
        conversation={{
          messages: [],
          draft: "",
          isStreaming: false,
          error: null,
          onDraftChange: vi.fn(),
          onSend: vi.fn(),
          onStop: vi.fn(),
        }}
        scroll={{
          showToBottom: true,
          onScrollToBottom: vi.fn(),
        }}
      />,
    );
    expect(screen.queryByRole("button", { name: /回到底部/ })).toBeNull();
  });

  it("T-044 输入舱整宽停靠并带一层不拦截指针的渐隐遮挡，正文不暴露在半透明缝隙里", () => {
    const messages: ChatMessage[] = [{ id: "u-1", role: "user", content: "你好" }];
    renderWorkspace({ messages });

    const dock = document.querySelector("[data-composer-dock]");
    expect(dock).not.toBeNull();
    // 停靠层不设 max-w：底缝要整宽铺满，正文在阅读列两侧也不漏。
    expect(dock?.className).not.toContain("max-w-");

    const veil = document.querySelector("[data-composer-fade]");
    expect(veil).not.toBeNull();
    expect(veil).toHaveAttribute("aria-hidden", "true");

    // 阅读列收在停靠层内部，且遮挡层排在阅读列之前（避免盖住输入舱本身）。
    const column = screen.getByLabelText("输入消息").closest("form")?.parentElement;
    expect(dock?.contains(column ?? null)).toBe(true);
    expect(
      (veil as Element).compareDocumentPosition(column as Node) & Node.DOCUMENT_POSITION_FOLLOWING,
    ).toBe(Node.DOCUMENT_POSITION_FOLLOWING);
  });

  it("就绪新会话空态仅保留轻标志与标题，不渲染模型副标题与起手卡片，且输入舱固定停靠在底部", () => {
    renderWorkspace({
      messages: [],
      workspaceRoot: "C:\\work\\zach-agent",
    });

    const heading = screen.getByRole("heading", { level: 1, name: "开始新对话" });
    expect(heading).toBeInTheDocument();
    expect(screen.queryByRole("button", { name: /审阅当前改动/ })).toBeNull();
    expect(screen.queryByRole("button", { name: /定位报错与失败测试/ })).toBeNull();
    expect(screen.queryByRole("button", { name: /梳理模块调用链/ })).toBeNull();
    expect(heading.parentElement?.querySelector("p")).toBeNull();

    const dock = document.querySelector("[data-composer-dock]");
    expect(dock).not.toBeNull();
    expect(dock?.contains(screen.getByLabelText("输入消息"))).toBe(true);
    expect(
      heading.compareDocumentPosition(dock as Node) & Node.DOCUMENT_POSITION_FOLLOWING,
    ).toBe(Node.DOCUMENT_POSITION_FOLLOWING);
  });

  it("T-043 静止态离开底部时展示单向下箭头，点击触发 onScrollToBottom", async () => {
    const onScrollToBottom = vi.fn();
    renderWorkspace({
      messages: [
        { id: "u-1", role: "user", content: "测试问题" },
        { id: "a-1", role: "assistant", content: "测试回答", status: "completed" },
      ],
      isStreaming: false,
      showScrollToBottom: true,
      onScrollToBottom,
    });

    const button = screen.getByRole("button", { name: "回到底部" });
    expect(button).toHaveAttribute("title", "回到底部");
    expect(button.querySelector("svg.lucide-arrow-down")).not.toBeNull();
    expect(button.querySelector("svg.lucide-chevrons-down")).toBeNull();
    expect(button.querySelector(".animate-breathe")).toBeNull();

    await userEvent.click(button);
    expect(onScrollToBottom).toHaveBeenCalledOnce();
  });

  it("T-043 运行中离开底部时切换为带呼吸动效的双向下箭头，运行结束后切回单箭头", () => {
    const messages: ChatMessage[] = [
      { id: "u-1", role: "user", content: "继续生成" },
      { id: "a-1", role: "assistant", content: "正在输出", status: "streaming" },
    ];
    const { rerender } = renderWorkspace({
      messages,
      isStreaming: true,
      showScrollToBottom: true,
    });

    const runningButton = screen.getByRole("button", { name: "回到底部（正在生成）" });
    expect(runningButton).toHaveAttribute("title", "回到底部（正在生成）");
    expect(runningButton.querySelector("svg.lucide-chevrons-down.animate-breathe")).not.toBeNull();
    expect(runningButton.querySelector("svg.lucide-arrow-down")).toBeNull();

    rerender(
      <ChatWorkspace
        isDesktop
        onOpenSettings={vi.fn()}
        runtime={{
          status: readyStatus,
          loading: false,
          error: null,
        }}
        conversation={{
          messages: [
                    { id: "u-1", role: "user", content: "继续生成" },
                    { id: "a-1", role: "assistant", content: "输出完成", status: "completed" },
                  ],
          draft: "",
          isStreaming: false,
          error: null,
          onDraftChange: vi.fn(),
          onSend: vi.fn(),
          onStop: vi.fn(),
        }}
        scroll={{
          showToBottom: true,
          onScrollToBottom: vi.fn(),
        }}
      />,
    );

    const idleButton = screen.getByRole("button", { name: "回到底部" });
    expect(idleButton).toHaveAttribute("title", "回到底部");
    expect(idleButton.querySelector("svg.lucide-arrow-down")).not.toBeNull();
    expect(idleButton.querySelector("svg.lucide-chevrons-down")).toBeNull();
    expect(idleButton.querySelector(".animate-breathe")).toBeNull();
  });

  it("T-043 仅存在待展示审批卡且离开底部时也渲染回到底部按钮", () => {
    renderWorkspace({
      messages: [],
      approvals: [
        {
          sessionId: "sess-1",
          runId: "run-1",
          stepIndex: 0,
          toolUseId: "tu-1",
          toolName: "terminal_exec",
          arguments: { command: "echo hi" },
          reason: "执行命令",
          riskLevel: "medium",
          status: "pending",
        },
      ],
      isStreaming: true,
      showScrollToBottom: true,
    });

    expect(screen.getByRole("button", { name: "回到底部（正在生成）" })).toBeVisible();
  });

  it("T-051 透传 workspaceRoot 还原 file_list 目录路径，并在审批收敛后恢复输入舱默认占位符与实心停止按钮", () => {
    const step: ChatMessage = {
      id: "a-ws",
      role: "assistant",
      content: "",
      status: "streaming",
      runId: "run-ws",
      steps: [
        {
          id: "run-ws:step:0",
          stepIndex: 0,
          toolCalls: [
            {
              toolUseId: "tu-list",
              toolName: "file_list",
              arguments: { path: "." },
              status: "running",
            },
          ],
          status: "running",
        },
      ],
    };
    const pendingCard: ApprovalCardItem = {
      sessionId: "sess-1",
      runId: "run-ws",
      stepIndex: 0,
      toolUseId: "tu-list",
      toolName: "file_list",
      arguments: { path: "." },
      reason: "工具 `file_list` 未命中任何放行规则，按默认策略需人工审批",
      riskLevel: "medium",
      status: "pending",
    };

    const { rerender } = renderWorkspace({
      isStreaming: true,
      workspaceRoot: "C:\\work\\zach-agent",
      messages: [{ id: "u-ws", role: "user", content: "看看根目录" }, step],
      approvals: [pendingCard],
    });

    const card = screen.getByRole("group", { name: "请求列出目录" });
    expect(card.querySelector("pre")).toHaveTextContent("C:\\work\\zach-agent");
    expect(within(card).queryByText(/未命中任何放行规则/)).toBeNull();
    expect(screen.getByLabelText("输入消息")).toHaveAttribute("placeholder", "请先处理上方审批请求");
    expect(screen.getByRole("button", { name: "停止生成" })).toBeEnabled();

    rerender(
      <ChatWorkspace
        isDesktop
        onOpenSettings={vi.fn()}
        runtime={{
          status: readyStatus,
          loading: false,
          error: null,
        }}
        conversation={{
          messages: [{ id: "u-ws", role: "user", content: "看看根目录" }, step],
          draft: "",
          isStreaming: true,
          error: null,
          onDraftChange: vi.fn(),
          onSend: vi.fn(),
          onStop: vi.fn(),
        }}
        workspace={{
          root: "C:\\work\\zach-agent",
        }}
        approvals={{
          items: [{ ...pendingCard, status: "approved", submittedDecision: "once" }],
        }}
      />,
    );

    expect(screen.getByLabelText("输入消息")).toHaveAttribute("placeholder", "输入消息…");
    expect(screen.getByRole("button", { name: "停止生成" })).toBeEnabled();
    // 审批通过后卡片从工具行下方退场，不残留大框占位。
    expect(document.querySelector('[data-approval-card="tu-list"]')).toBeNull();
    expect(screen.queryByText("已允许本次")).toBeNull();

    // 无步骤时的同轮兜底卡获批退场后，流式阶段提示恢复展示且无空卡片残留。
    const streamingNoSteps: ChatMessage = {
      id: "a-empty-steps",
      role: "assistant",
      content: "",
      status: "streaming",
      runId: "run-fallback",
      steps: [],
    };
    rerender(
      <ChatWorkspace
        isDesktop
        onOpenSettings={vi.fn()}
        runtime={{
          status: readyStatus,
          loading: false,
          error: null,
        }}
        conversation={{
          messages: [{ id: "u-fb", role: "user", content: "检查环境" }, streamingNoSteps],
          draft: "",
          isStreaming: true,
          error: null,
          onDraftChange: vi.fn(),
          onSend: vi.fn(),
          onStop: vi.fn(),
        }}
        workspace={{
          root: "C:\\work\\zach-agent",
        }}
        approvals={{
          items: [
                    {
                      ...pendingCard,
                      runId: "run-fallback",
                      toolUseId: "tu-fb-approved",
                      status: "approved",
                      submittedDecision: "once",
                    },
                  ],
        }}
      />,
    );
    expect(document.querySelector('[data-approval-card="tu-fb-approved"]')).toBeNull();
    expect(screen.getByRole("status")).toHaveTextContent("等待模型响应");

    // 空消息会话仅含孤立 approved 卡时：不误判 hasConversation，维持“开始新对话”空态且不显示回到底部按钮。
    rerender(
      <ChatWorkspace
        isDesktop
        onOpenSettings={vi.fn()}
        runtime={{
          status: readyStatus,
          loading: false,
          error: null,
        }}
        conversation={{
          messages: [],
          draft: "",
          isStreaming: false,
          error: null,
          onDraftChange: vi.fn(),
          onSend: vi.fn(),
          onStop: vi.fn(),
        }}
        workspace={{
          root: "C:\\work\\zach-agent",
        }}
        approvals={{
          items: [
                    {
                      ...pendingCard,
                      runId: "run-orphan",
                      toolUseId: "tu-orphan-approved",
                      status: "approved",
                      submittedDecision: "once",
                    },
                  ],
        }}
        scroll={{
          showToBottom: true,
        }}
      />,
    );
    expect(screen.getByRole("heading", { level: 1, name: "开始新对话" })).toBeInTheDocument();
    expect(document.querySelector("[data-approval-card]")).toBeNull();
    expect(screen.queryByRole("button", { name: "回到底部" })).toBeNull();

    // 空消息会话含孤立 denied 卡时：以单行轻量状态行呈现且不保留大卡片框。
    rerender(
      <ChatWorkspace
        isDesktop
        onOpenSettings={vi.fn()}
        runtime={{
          status: readyStatus,
          loading: false,
          error: null,
        }}
        conversation={{
          messages: [],
          draft: "",
          isStreaming: false,
          error: null,
          onDraftChange: vi.fn(),
          onSend: vi.fn(),
          onStop: vi.fn(),
        }}
        workspace={{
          root: "C:\\work\\zach-agent",
        }}
        approvals={{
          items: [
                    {
                      ...pendingCard,
                      runId: "run-orphan",
                      toolUseId: "tu-orphan-denied",
                      status: "denied",
                      resolvedReason: "用户拒绝",
                    },
                  ],
        }}
      />,
    );
    const orphanDenied = document.querySelector('[data-approval-card="tu-orphan-denied"]') as HTMLElement;
    expect(orphanDenied).not.toBeNull();
    expect(orphanDenied).toHaveAttribute("role", "status");
    expect(orphanDenied).not.toHaveClass("border-border-strong");
    expect(orphanDenied).toHaveTextContent("已拒绝：用户拒绝");
  });

  it("含报错工具的失败步：多行工具同文错误完整不截断单处展示，terminal_exec 退出码与拒绝审批不吞掉步级错误", () => {
    const multiLineMessage = "第一行错误原因\n第二行完整细节";
    const { rerender } = renderWorkspace({
      messages: [
        { id: "u-err-1", role: "user", content: "写文件" },
        {
          id: "a-err-1",
          role: "assistant",
          content: "",
          status: "failed",
          runId: "run-err-1",
          steps: [
            {
              id: "run-err-1:step:0",
              stepIndex: 0,
              status: "failed",
              error: multiLineMessage,
              toolCalls: [
                {
                  toolUseId: "tu-multi-err",
                  toolName: "file_write",
                  arguments: { path: "out.txt" },
                  status: "error",
                  output: {
                    content: [{ type: "text", text: multiLineMessage }],
                    isError: true,
                  },
                },
              ],
            },
          ],
        },
      ],
      chatError: { code: "PROVIDER_ERROR", message: multiLineMessage, retryable: false },
    });

    // 多行失败原因在工具行完整呈现（含第 2 行，不被 firstLine 截断）且输入舱不重复弹红框。
    const singleAlert = screen.getByRole("alert");
    expect(singleAlert).toHaveTextContent("第一行错误原因");
    expect(singleAlert).toHaveTextContent("第二行完整细节");
    expect(screen.getAllByRole("alert")).toHaveLength(1);
    expect(screen.queryByText(/模型服务请求失败/)).toBeNull();

    // terminal_exec 规范出参仅渲染“退出码 1”时，输入舱保留单处步级错误横幅，绝不吞掉“上游返回 503”。
    rerender(
      <ChatWorkspace
        isDesktop
        onOpenSettings={vi.fn()}
        runtime={{
          status: readyStatus,
          loading: false,
          error: null,
        }}
        conversation={{
          messages: [
                    { id: "u-err-2", role: "user", content: "跑命令" },
                    {
                      id: "a-err-2",
                      role: "assistant",
                      content: "",
                      status: "failed",
                      runId: "run-err-2",
                      steps: [
                        {
                          id: "run-err-2:step:0",
                          stepIndex: 0,
                          status: "failed",
                          error: "上游返回 503",
                          toolCalls: [
                            {
                              toolUseId: "tu-term-err",
                              toolName: "terminal_exec",
                              arguments: { command: "curl api" },
                              status: "error",
                              output: {
                                content: [{ type: "text", text: "exit_code: 1\nstderr:\n上游返回 503" }],
                                isError: true,
                              },
                            },
                          ],
                        },
                      ],
                    },
                  ],
          draft: "",
          isStreaming: false,
          error: { code: "PROVIDER_ERROR", message: "上游返回 503", retryable: true },
          onDraftChange: vi.fn(),
          onSend: vi.fn(),
          onStop: vi.fn(),
        }}
      />,
    );
    expect(screen.getByText("退出码 1", { selector: "li > p" })).toBeVisible();
    const termAlert = screen.getByRole("alert");
    expect(termAlert).toHaveTextContent("模型服务请求失败（可重试）：上游返回 503");

    // 无出参报错工具带 denied 审批卡时，工具行显示“已拒绝：用户拒绝”，输入舱保留单处“上游返回 503”。
    rerender(
      <ChatWorkspace
        isDesktop
        onOpenSettings={vi.fn()}
        runtime={{
          status: readyStatus,
          loading: false,
          error: null,
        }}
        conversation={{
          messages: [
                    { id: "u-err-3", role: "user", content: "修改文件" },
                    {
                      id: "a-err-3",
                      role: "assistant",
                      content: "",
                      status: "failed",
                      runId: "run-err-3",
                      steps: [
                        {
                          id: "run-err-3:step:0",
                          stepIndex: 0,
                          status: "failed",
                          error: "上游返回 503",
                          toolCalls: [
                            {
                              toolUseId: "tu-denied-err",
                              toolName: "file_write",
                              arguments: { path: "a.txt" },
                              status: "error",
                            },
                          ],
                        },
                      ],
                    },
                  ],
          draft: "",
          isStreaming: false,
          error: { code: "PROVIDER_ERROR", message: "上游返回 503", retryable: true },
          onDraftChange: vi.fn(),
          onSend: vi.fn(),
          onStop: vi.fn(),
        }}
        approvals={{
          items: [
                    {
                      sessionId: "sess-1",
                      runId: "run-err-3",
                      stepIndex: 0,
                      toolUseId: "tu-denied-err",
                      toolName: "file_write",
                      arguments: { path: "a.txt" },
                      reason: "写入工作区外",
                      riskLevel: "medium",
                      status: "denied",
                      resolvedReason: "用户拒绝",
                    },
                  ],
        }}
      />,
    );
    expect(screen.getByText("已拒绝：用户拒绝")).toBeVisible();
    expect(screen.getByRole("alert")).toHaveTextContent("模型服务请求失败（可重试）：上游返回 503");
  });

  it("展示用户发送时间与助手终态底部时间（流式态隐藏、多步 ReAct 仅底部一次）", () => {
    const userTs = new Date(2026, 11, 9, 9, 8, 7).getTime();
    const completedTs = new Date(2026, 11, 9, 9, 8, 25).getTime();
    const cancelledTs = new Date(2026, 11, 9, 9, 9, 10).getTime();
    const maxStepsTs = new Date(2026, 11, 9, 9, 10, 15).getTime();
    const failedTs = new Date(2026, 11, 9, 9, 11, 20).getTime();
    const streamingTs = new Date(2026, 11, 9, 9, 12, 30).getTime();

    const { container } = renderWorkspace({
      messages: [
        { id: "s1:msg:0", role: "user", content: "第一轮提问", createdAtMs: userTs },
        {
          id: "s1:msg:1",
          role: "assistant",
          content: "多步最终结论",
          createdAtMs: completedTs,
          status: "completed",
          steps: [
            {
              id: "r1:step:0",
              stepIndex: 0,
              status: "completed",
              text: "先读文件",
              toolCalls: [
                {
                  toolUseId: "tu-1",
                  toolName: "file_read",
                  arguments: { path: "README.md" },
                  status: "completed",
                },
              ],
            },
            {
              id: "r1:step:1",
              stepIndex: 1,
              status: "completed",
              text: "多步最终结论",
              toolCalls: [],
            },
          ],
        },
        {
          id: "s1:msg:2",
          role: "assistant",
          content: "中断前内容",
          createdAtMs: cancelledTs,
          status: "cancelled",
        },
        {
          id: "s1:msg:3",
          role: "assistant",
          content: "步数上限内容",
          createdAtMs: maxStepsTs,
          status: "max_steps_exceeded",
        },
        {
          id: "s1:msg:4",
          role: "assistant",
          content: "",
          createdAtMs: failedTs,
          status: "failed",
        },
        {
          id: "s1:msg:5",
          role: "assistant",
          content: "正在流式输出",
          createdAtMs: streamingTs,
          status: "streaming",
        },
        { id: "msg-99", role: "user", content: "尚未落盘消息" },
      ],
    });

    const userBlocks = container.querySelectorAll('[data-message-role="user"]');
    expect(within(userBlocks[0] as HTMLElement).getByText("2026-12-09 09:08:07")).toBeVisible();
    expect(userBlocks[1]?.querySelector("time")).toBeNull();

    const assistantBlocks = container.querySelectorAll('[data-message-role="assistant"]');
    // 多步 ReAct 仅在最底部渲染一次时间。
    expect(assistantBlocks[0]?.querySelectorAll("time")).toHaveLength(1);
    expect(within(assistantBlocks[0] as HTMLElement).getByText("2026-12-09 09:08:25")).toBeVisible();
    expect(within(assistantBlocks[1] as HTMLElement).getByText("2026-12-09 09:09:10")).toBeVisible();
    expect(within(assistantBlocks[2] as HTMLElement).getByText("2026-12-09 09:10:15")).toBeVisible();
    expect(within(assistantBlocks[3] as HTMLElement).getByText("2026-12-09 09:11:20")).toBeVisible();
    // streaming 状态不显示时间。
    expect(assistantBlocks[4]?.querySelector("time")).toBeNull();
    expect(screen.queryByText("2026-12-09 09:12:30")).toBeNull();
  });

  it("用户消息复制按钮复制原文并 1.5s 恢复，生成中可用且剪贴板拒绝时静默不打断", async () => {
    vi.useFakeTimers();
    try {
      const writeText = vi.fn().mockResolvedValueOnce(undefined).mockRejectedValueOnce(new Error("denied"));
      Object.defineProperty(navigator, "clipboard", {
        configurable: true,
        value: { writeText },
      });

      const rawContent = "保留 *原样* 符号\n第二行 `code`";
      renderWorkspace({
        isStreaming: true,
        messages: [
          {
            id: "s1:msg:0",
            role: "user",
            content: rawContent,
            createdAtMs: new Date(2026, 11, 9, 10, 0, 0).getTime(),
          },
        ],
      });

      const copyBtn = screen.getByRole("button", { name: "复制消息" });
      expect(copyBtn).toBeEnabled();

      await act(async () => {
        fireEvent.click(copyBtn);
        await Promise.resolve();
      });
      expect(writeText).toHaveBeenCalledWith(rawContent);
      expect(screen.getByRole("button", { name: "已复制消息" })).toBeInTheDocument();

      await act(async () => {
        await vi.advanceTimersByTimeAsync(1500);
      });
      expect(screen.getByRole("button", { name: "复制消息" })).toBeInTheDocument();

      // 第二次剪贴板失败时静默保持未复制图标，不抛错。
      await act(async () => {
        fireEvent.click(screen.getByRole("button", { name: "复制消息" }));
        await Promise.resolve();
      });
      expect(writeText).toHaveBeenCalledTimes(2);
      expect(screen.queryByRole("button", { name: "已复制消息" })).toBeNull();
    } finally {
      vi.useRealTimers();
    }
  });

  it("用户消息回退按钮覆盖流式、非桌面、未落盘与繁忙禁用态，就绪态触发回退回调", async () => {
    const user = userEvent.setup();
    const onRequestRewind = vi.fn();
    const committedMsg: ChatMessage = {
      id: "s1:msg:0",
      role: "user",
      content: "已落盘提问",
      createdAtMs: new Date(2026, 11, 9, 10, 0, 0).getTime(),
    };
    const optimisticMsg: ChatMessage = {
      id: "msg-1",
      role: "user",
      content: "乐观临时消息",
    };

    const { rerender } = render(
      <ChatWorkspace
        isDesktop={true}
        onOpenSettings={vi.fn()}
        runtime={{
          status: readyStatus,
          loading: false,
          error: null,
        }}
        conversation={{
          messages: [committedMsg, optimisticMsg],
          draft: "",
          isStreaming: false,
          error: null,
          onDraftChange: vi.fn(),
          onSend: vi.fn(),
          onStop: vi.fn(),
        }}
        rewind={{
          onRequest: onRequestRewind,
        }}
      />,
    );

    const rewindButtons = screen.getAllByRole("button", { name: "回退到此消息" });
    const firstRewindBtn = rewindButtons[0];
    const secondRewindBtn = rewindButtons[1];
    expect(firstRewindBtn).toBeEnabled();
    expect(secondRewindBtn).toBeDisabled();
    if (!firstRewindBtn) throw new Error("未找到首条回退按钮");

    await user.click(firstRewindBtn);
    expect(onRequestRewind).toHaveBeenCalledWith(committedMsg);

    // 生成中禁用。
    rerender(
      <ChatWorkspace
        isDesktop={true}
        onOpenSettings={vi.fn()}
        runtime={{
          status: readyStatus,
          loading: false,
          error: null,
        }}
        conversation={{
          messages: [committedMsg],
          draft: "",
          isStreaming: true,
          error: null,
          onDraftChange: vi.fn(),
          onSend: vi.fn(),
          onStop: vi.fn(),
        }}
        rewind={{
          onRequest: onRequestRewind,
        }}
      />,
    );
    expect(screen.getByRole("button", { name: "回退到此消息" })).toBeDisabled();

    // 非桌面预览态禁用。
    rerender(
      <ChatWorkspace
        isDesktop={false}
        onOpenSettings={vi.fn()}
        runtime={{
          status: readyStatus,
          loading: false,
          error: null,
        }}
        conversation={{
          messages: [committedMsg],
          draft: "",
          isStreaming: false,
          error: null,
          onDraftChange: vi.fn(),
          onSend: vi.fn(),
          onStop: vi.fn(),
        }}
        rewind={{
          onRequest: onRequestRewind,
        }}
      />,
    );
    expect(screen.getByRole("button", { name: "回退到此消息" })).toBeDisabled();

    // 回退准备中/繁忙态标记 aria-busy 并拦截重入点击（不置 DOM disabled 以避免弹窗前失焦）。
    onRequestRewind.mockClear();
    rerender(
      <ChatWorkspace
        isDesktop={true}
        onOpenSettings={vi.fn()}
        runtime={{
          status: readyStatus,
          loading: false,
          error: null,
        }}
        conversation={{
          messages: [committedMsg],
          draft: "",
          isStreaming: false,
          error: null,
          onDraftChange: vi.fn(),
          onSend: vi.fn(),
          onStop: vi.fn(),
        }}
        rewind={{
          busy: true,
          onRequest: onRequestRewind,
        }}
      />,
    );
    const busyRewindBtn = screen.getByRole("button", { name: "回退到此消息" });
    expect(busyRewindBtn).toHaveAttribute("aria-busy", "true");
    await user.click(busyRewindBtn);
    expect(onRequestRewind).not.toHaveBeenCalled();
  });

  it("T-073 输入舱下方按需渲染会话统计信息带（总耗时、速率、缓存命中），无步骤时整行隐藏", () => {
    const { rerender } = renderWorkspace({
      messages: [
        { id: "u-1", role: "user", content: "纯文本问答", createdAtMs: 1_700_000_000_000 },
        {
          id: "a-1",
          role: "assistant",
          content: "直接回答",
          createdAtMs: 1_700_000_001_000,
          status: "completed",
        },
      ],
    });
    expect(screen.queryByRole("region", { name: "会话统计" })).toBeNull();

    // 仅含耗时的步骤：只渲染耗时，不虚构速率与 0% 缓存命中。
    rerender(
      <ChatWorkspace
        isDesktop={true}
        onOpenSettings={vi.fn()}
        runtime={{
          status: readyStatus,
          loading: false,
          error: null,
        }}
        conversation={{
          messages: [
                    { id: "u-1", role: "user", content: "执行一次", createdAtMs: 1_700_000_000_000 },
                    {
                      id: "a-1",
                      role: "assistant",
                      content: "完成",
                      createdAtMs: 1_700_000_002_000,
                      status: "completed",
                      steps: [
                        {
                          id: "r1:step:0",
                          stepIndex: 0,
                          status: "completed",
                          durationMs: 18_400,
                          toolCalls: [],
                        },
                      ],
                    },
                  ],
          draft: "",
          isStreaming: false,
          error: null,
          onDraftChange: vi.fn(),
          onSend: vi.fn(),
          onStop: vi.fn(),
        }}
      />,
    );
    const partialBar = screen.getByRole("region", { name: "会话统计" });
    expect(partialBar).toHaveTextContent("耗时 18.4s");
    expect(partialBar).not.toHaveTextContent("tok/s");
    expect(partialBar).not.toHaveTextContent("缓存命中");

    // 完整上报耗时、速率与缓存读：三项同时渲染并附精确悬浮说明。
    rerender(
      <ChatWorkspace
        isDesktop={true}
        onOpenSettings={vi.fn()}
        runtime={{
          status: readyStatus,
          loading: false,
          error: null,
        }}
        conversation={{
          messages: [
                    { id: "u-1", role: "user", content: "多步分析", createdAtMs: 1_700_000_000_000 },
                    {
                      id: "a-1",
                      role: "assistant",
                      content: "分析完成",
                      createdAtMs: 1_700_000_084_000,
                      status: "completed",
                      steps: [
                        {
                          id: "r1:step:0",
                          stepIndex: 0,
                          status: "completed",
                          durationMs: 84_000,
                          firstTokenMs: 400,
                          modelDurationMs: 2_400,
                          usage: {
                            inputTokens: 1_000,
                            outputTokens: 125,
                            cacheReadTokens: 740,
                          },
                          toolCalls: [],
                        },
                      ],
                    },
                  ],
          draft: "",
          isStreaming: false,
          error: null,
          onDraftChange: vi.fn(),
          onSend: vi.fn(),
          onStop: vi.fn(),
        }}
      />,
    );
    const fullBar = screen.getByRole("region", { name: "会话统计" });
    expect(fullBar).toHaveTextContent("耗时 1m 24s");
    expect(fullBar).toHaveTextContent("62.5 tok/s");
    expect(fullBar).toHaveTextContent("缓存命中 74%");
    expect(fullBar.querySelector("[data-session-duration]")).toHaveAttribute(
      "title",
      "本会话累计执行耗时 1m 24s（统计 1 步）",
    );
    expect(fullBar.querySelector("[data-session-rate]")).toHaveAttribute(
      "title",
      "本会话平均速率 62.5 tok/s：下行 125 / 纯生成 2.0s（统计 1 步）",
    );
    expect(fullBar.querySelector("[data-session-cache]")).toHaveAttribute(
      "title",
      "本会话缓存命中 74%：缓存读 740 / 上行 1,000（统计 1 步）",
    );
  });
});
