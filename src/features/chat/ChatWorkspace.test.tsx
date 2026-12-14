import { fireEvent, render, screen, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { describe, expect, it, vi } from "vitest";

import type { ApprovalCardItem, ChatMessage } from "@/types/ui-chat";

import { ChatWorkspace } from "./ChatWorkspace";
import { EMPTY_COMPOSER_DRAFT } from "./composer/slash-commands";
import { readyStatus, renderWorkspace, UNIVERSAL_EFFORTS } from "./tests/chat-workspace-fixtures.test.helper";

describe("ChatWorkspace 键盘交互、流式状态、空态与回底控件", () => {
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
            draft: EMPTY_COMPOSER_DRAFT,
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
        runtime={{ status: readyStatus, loading: false, error: null }}
        conversation={{
          messages: [
            { id: "a-1", role: "assistant", content: "第一段\n折行内容\n\n<img src=x onerror=alert(1)>", status: "streaming", isThinking: false },
            { id: "a-2", role: "assistant", content: "达到上限", status: "max_steps_exceeded" },
            { id: "a-3", role: "assistant", content: "", status: "failed" },
          ],
          draft: EMPTY_COMPOSER_DRAFT,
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

    const userText = screen.getByText("# x");
    expect(userText.closest("h1, ul, li")).toBeNull();
    expect(screen.getByText("- 项 **粗** `c`").closest("ul, li, strong, code")).toBeNull();

    const assistant = screen.getByRole("article");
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
    await userEvent.click(screen.getByRole("button", { name: "前往设置" }), { delay: null });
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
      chatError: { code: "INVALID_WORKSPACE", message: "目录已删除", retryable: false },
      onPickWorkspace,
      onClearWorkspace,
    });

    const alert = screen.getByRole("alert");
    expect(alert).toHaveTextContent("工作区路径不可用：目录已删除");
    await userEvent.click(within(alert).getByRole("button", { name: "重选工作区" }), { delay: null });
    expect(onPickWorkspace).toHaveBeenCalledOnce();
    await userEvent.click(within(alert).getByRole("button", { name: "解除绑定" }), { delay: null });
    expect(onClearWorkspace).toHaveBeenCalledOnce();

    rerender(
      <ChatWorkspace
        isDesktop
        onOpenSettings={vi.fn()}
        runtime={{ status: readyStatus, loading: false, error: null }}
        conversation={{
          messages: [],
          draft: EMPTY_COMPOSER_DRAFT,
          isStreaming: false,
          error: { code: "INTERNAL_ERROR", message: "工作区日志写入失败", retryable: false },
          onDraftChange: vi.fn(),
          onSend: vi.fn(),
          onStop: vi.fn(),
        }}
        workspace={{ onPick: onPickWorkspace, onClear: onClearWorkspace }}
      />,
    );
    expect(screen.queryByRole("button", { name: "重选工作区" })).toBeNull();
    expect(screen.queryByRole("button", { name: "解除绑定" })).toBeNull();
  });

  it("工作区触发器与浮层仅支持选择，进入流式态关闭且恢复空闲不重弹，预览模式提示不可用", async () => {
    const user = userEvent.setup({ delay: null });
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
    await user.click(trigger);
    const dialog = screen.getByRole("dialog", { name: "会话工作区" });
    expect(within(dialog).queryByRole("textbox")).toBeNull();
    await user.click(within(dialog).getByRole("button", { name: /other-project/ }));
    expect(onSelectWorkspace).toHaveBeenCalledWith("/repo/other-project");

    await user.click(trigger);
    await user.click(screen.getByRole("button", { name: "打开文件夹..." }));
    expect(onPickWorkspace).toHaveBeenCalledOnce();
    await user.click(trigger);
    await user.click(screen.getByRole("button", { name: /不使用工作区/ }));
    expect(onClearWorkspace).toHaveBeenCalledOnce();

    await user.click(trigger);
    const makeProps = (isDesktop: boolean, isStreaming: boolean) => ({
      isDesktop,
      onOpenSettings: vi.fn(),
      runtime: { status: isDesktop ? readyStatus : null, loading: false, error: null },
      conversation: { messages: [], draft: EMPTY_COMPOSER_DRAFT, isStreaming, error: null, onDraftChange: vi.fn(), onSend: vi.fn(), onStop: vi.fn() },
      ...(isDesktop ? { workspace: { root: "/repo/zach-agent" } } : {}),
    });
    rerender(<ChatWorkspace {...makeProps(true, true)} />);
    expect(screen.getByRole("button", { name: "当前工作区：/repo/zach-agent" })).toBeDisabled();
    expect(screen.queryByRole("dialog", { name: "会话工作区" })).toBeNull();
    rerender(<ChatWorkspace {...makeProps(true, false)} />);
    expect(screen.queryByRole("dialog", { name: "会话工作区" })).toBeNull();
    rerender(<ChatWorkspace {...makeProps(false, false)} />);
    await user.click(screen.getByRole("button", { name: "绑定会话工作区" }));
    const previewDialog = screen.getByRole("dialog", { name: "会话工作区" });
    expect(previewDialog).toHaveTextContent("当前为浏览器预览模式");
    expect(within(previewDialog).queryByRole("button", { name: "打开文件夹..." })).toBeNull();
  });

  it("ChatEmptyState 正确区分无连接配置、无可用模型、未配密钥与就绪四态且不硬编码 Anthropic", () => {
    const emptyBase = {
      platform: "windows" as const,
      defaultModelMode: "recent" as const,
      defaultModel: null,
      reasoningEffort: null,
      defaultReasoningEffort: "high" as const,
      supportedReasoningEfforts: UNIVERSAL_EFFORTS,
      maxSteps: null,
      autoCompactEnabled: true,
      autoCompactThresholdPercent: 85,
      providerPresets: [],
      favoriteModels: [],
      recentModels: [],
    };
    const gwProfile = (syncedModels: string[], apiKeyConfigured: boolean) => ({
      id: "chat-relay",
      name: "企业内部网关",
      preset: "custom" as const,
      protocol: "openai_chat_completions" as const,
      baseUrl: "https://gw.internal",
      custom: { protocol: "openai_chat_completions" as const, baseUrl: "https://gw.internal", includeUsage: true },
      maxOutputTokens: null,
      syncedModels,
      customModels: [],
      supportsModelListing: true,
      apiKeyConfigured,
      modelOverrides: {},
      resolvedModels: {},
    });
    const renderRuntime = (status: typeof readyStatus) => (
      <ChatWorkspace
        isDesktop
        onOpenSettings={vi.fn()}
        runtime={{ status, loading: false, error: null }}
        conversation={{ messages: [], draft: EMPTY_COMPOSER_DRAFT, isStreaming: false, error: null, onDraftChange: vi.fn(), onSend: vi.fn(), onStop: vi.fn() }}
      />
    );

    const { rerender } = renderWorkspace({
      runtimeStatus: { ...emptyBase, activeProfileId: null, activeModel: null, profiles: [] },
    });
    expect(screen.getByRole("heading", { level: 1, name: "尚未配置模型连接" })).toBeInTheDocument();

    rerender(
      renderRuntime({
        ...emptyBase,
        defaultModelMode: "manual",
        defaultModel: null,
        activeProfileId: null,
        activeModel: null,
        profiles: [gwProfile(["deepseek-chat"], true)],
      }),
    );
    expect(screen.getByRole("heading", { level: 1, name: "原指定的默认模型已失效" })).toBeInTheDocument();
    expect(screen.getByText(/重新指定默认模型/)).toBeInTheDocument();

    rerender(renderRuntime({ ...emptyBase, defaultModelMode: "manual", defaultModel: null, activeProfileId: "chat-relay", activeModel: "deepseek-chat", profiles: [gwProfile(["deepseek-chat"], true)] }));
    expect(screen.getByRole("heading", { level: 1, name: "开始新对话" })).toBeInTheDocument();

    rerender(renderRuntime({ ...emptyBase, activeProfileId: "chat-relay", activeModel: null, profiles: [gwProfile([], true)] }));
    expect(screen.getByRole("heading", { level: 1, name: "尚未选择可用模型" })).toBeInTheDocument();
    expect(screen.getByText(/请为「企业内部网关」/)).toBeInTheDocument();

    rerender(renderRuntime({ ...emptyBase, activeProfileId: "chat-relay", activeModel: "deepseek-chat", profiles: [gwProfile(["deepseek-chat"], false)] }));
    expect(screen.getByRole("heading", { level: 1, name: "尚未配置 API 密钥" })).toBeInTheDocument();
    expect(screen.queryByText(/Anthropic/)).toBeNull();

    rerender(renderRuntime(readyStatus));
    expect(screen.getByRole("heading", { level: 1, name: "开始新对话" })).toBeInTheDocument();
    expect(screen.getByLabelText("输入消息")).toHaveAttribute("aria-placeholder", "输入消息…");
  });


  it("T-043 回到底部按钮：底部/空会话隐藏，离开底部区分静止与运行态并触发回调，存在待审卡也显示", async () => {
    const onScrollToBottom = vi.fn();
    const { rerender } = renderWorkspace({
      messages: [{ id: "u-1", role: "user", content: "你好" }],
      showScrollToBottom: false,
    });
    expect(screen.queryByRole("button", { name: /回到底部/ })).toBeNull();

    const makeProps = (messages: ChatMessage[], isStreaming: boolean, approvals?: readonly ApprovalCardItem[]) => ({
      isDesktop: true,
      onOpenSettings: vi.fn(),
      runtime: { status: readyStatus, loading: false, error: null },
      conversation: { messages, draft: EMPTY_COMPOSER_DRAFT, isStreaming, error: null, onDraftChange: vi.fn(), onSend: vi.fn(), onStop: vi.fn() },
      ...(approvals ? { approvals: { items: approvals } } : {}),
      scroll: { showToBottom: true, onScrollToBottom },
    });

    // 空会话不渲染，仅有待审卡时渲染运行态回底
    rerender(<ChatWorkspace {...makeProps([], false)} />);
    expect(screen.queryByRole("button", { name: /回到底部/ })).toBeNull();

    rerender(
      <ChatWorkspace
        {...makeProps([], true, [{ sessionId: "sess-1", runId: "run-1", stepIndex: 0, toolUseId: "tu-1", toolName: "exec", arguments: { command: "echo hi" }, reason: "执行命令", rememberOptions: [], status: "pending" }])}
      />,
    );
    expect(screen.getByRole("button", { name: "回到底部（正在生成）" })).toBeVisible();

    rerender(<ChatWorkspace {...makeProps([{ id: "u-1", role: "user", content: "问题" }, { id: "a-1", role: "assistant", content: "回答", status: "completed" }], false)} />);
    const idleBtn = screen.getByRole("button", { name: "回到底部" });
    await userEvent.click(idleBtn, { delay: null });
    expect(onScrollToBottom).toHaveBeenCalledOnce();
  });

  it("T-044 输入舱整宽停靠并带不拦截指针的渐隐遮挡层且位于空态标题之后", () => {
    const { rerender } = renderWorkspace({ messages: [{ id: "u-1", role: "user", content: "你好" }] });

    const column = screen.getByLabelText("输入消息").closest("form")?.parentElement?.parentElement as HTMLElement;
    const dock = column.parentElement as HTMLElement;
    const veil = column.previousElementSibling as HTMLElement;
    expect(veil).toHaveAttribute("aria-hidden", "true");
    expect(dock.contains(column)).toBe(true);
    expect(veil.compareDocumentPosition(column) & Node.DOCUMENT_POSITION_FOLLOWING).toBe(
      Node.DOCUMENT_POSITION_FOLLOWING,
    );

    rerender(
      <ChatWorkspace
        isDesktop
        onOpenSettings={vi.fn()}
        runtime={{ status: readyStatus, loading: false, error: null }}
        conversation={{ messages: [], draft: EMPTY_COMPOSER_DRAFT, isStreaming: false, error: null, onDraftChange: vi.fn(), onSend: vi.fn(), onStop: vi.fn() }}
      />,
    );
    const heading = screen.getByRole("heading", { level: 1, name: "开始新对话" });
    expect(heading.parentElement?.querySelector("p")).toBeNull();
    expect(screen.queryByRole("button", { name: /审阅当前改动|定位报错与失败测试|梳理模块调用链/ })).toBeNull();
    const emptyDock = screen.getByLabelText("输入消息").closest("form")?.parentElement?.parentElement?.parentElement as Node;
    expect(heading.compareDocumentPosition(emptyDock) & Node.DOCUMENT_POSITION_FOLLOWING).toBe(
      Node.DOCUMENT_POSITION_FOLLOWING,
    );
  });
});
