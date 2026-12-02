import { fireEvent, render, screen } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { describe, expect, it, vi } from "vitest";

import type { ChatMessage, IpcError, RuntimeStatusDto } from "@/types/chat";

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
  messages?: ChatMessage[];
  draft?: string;
  isStreaming?: boolean;
  chatError?: IpcError | null;
  onSend?: () => void;
  onStop?: () => void;
  onOpenSettings?: () => void;
}) {
  return render(
    <ChatWorkspace
      isDesktop
      runtimeStatus={readyStatus}
      runtimeLoading={false}
      runtimeError={null}
      messages={overrides?.messages ?? []}
      draft={overrides?.draft ?? "测试输入"}
      isStreaming={overrides?.isStreaming ?? false}
      chatError={overrides?.chatError ?? null}
      onDraftChange={vi.fn()}
      onSend={overrides?.onSend ?? vi.fn()}
      onStop={overrides?.onStop ?? vi.fn()}
      onOpenSettings={overrides?.onOpenSettings ?? vi.fn()}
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
});
