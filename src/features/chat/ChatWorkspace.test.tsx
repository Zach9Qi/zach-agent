import { fireEvent, render, screen, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { describe, expect, it, vi } from "vitest";

import type { ChatMessage } from "@/types/ui-chat";

import { ChatWorkspace } from "./ChatWorkspace";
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


  it("ChatEmptyState 正确区分无连接配置、无可用模型与未配密钥三态且不硬编码 Anthropic", () => {
    const { rerender } = renderWorkspace({
      runtimeStatus: {
        platform: "windows",
        activeProfileId: null,
        activeModel: null,
        reasoningEffort: null,
        supportedReasoningEfforts: UNIVERSAL_EFFORTS,
        maxSteps: null,
        autoCompactEnabled: true,
        autoCompactThresholdPercent: 85,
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
                    autoCompactEnabled: true,
                    autoCompactThresholdPercent: 85,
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
                        modelOverrides: {},
              resolvedModels: {},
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
                    autoCompactEnabled: true,
                    autoCompactThresholdPercent: 85,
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
                        modelOverrides: {},
              resolvedModels: {},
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
    expect(button.querySelector("svg")).not.toBeNull();
    expect(button.querySelector(".animate-breathe")).toBeNull();

    await userEvent.click(button);
    expect(onScrollToBottom).toHaveBeenCalledOnce();
  });

  it("T-043 运行中离开底部时切换为运行态回底按钮与呼吸提示，运行结束后切回静止态", () => {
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
    expect(runningButton.querySelector("svg")).not.toBeNull();
    expect(runningButton.querySelector(".animate-breathe")).not.toBeNull();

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
    expect(idleButton.querySelector("svg")).not.toBeNull();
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

});
