import { ArrowUp, ChevronDown, KeyRound, MessageSquare, Monitor, Square } from "lucide-react";
import { Fragment, type FormEvent, type KeyboardEvent, type ReactNode } from "react";

import { Button } from "@/lib/ui/button";
import type { ChatMessage, IpcError, RuntimeStatusDto } from "@/types/chat";

import { StepTimeline } from "./StepTimeline";
import { describeRunningAction, formatStepSummary } from "./trace-steps";

export interface ChatWorkspaceProps {
  isDesktop: boolean;
  runtimeStatus: RuntimeStatusDto | null;
  runtimeLoading: boolean;
  runtimeError: IpcError | null;
  sessionLoading?: boolean;
  messages: ChatMessage[];
  draft: string;
  isStreaming: boolean;
  chatError: IpcError | null;
  onDraftChange: (value: string) => void;
  onSend: () => void;
  onStop: () => void;
  onOpenSettings: () => void;
}

// T-013 不做完整 Markdown AST，按双换行分段、单换行折行安全渲染，严禁拼接原始 HTML。
function renderParagraphs(text: string): ReactNode {
  const paragraphs = text.split(/\n{2,}/);
  return paragraphs.map((paragraph, paragraphIndex) => {
    const lines = paragraph.split("\n");
    return (
      <p key={paragraphIndex} className="break-words">
        {lines.map((line, lineIndex) => (
          <Fragment key={lineIndex}>
            {lineIndex > 0 && <br />}
            {line}
          </Fragment>
        ))}
      </p>
    );
  });
}

function formatErrorHint(error: IpcError): string {
  switch (error.code) {
    case "MISSING_API_KEY":
      return `尚未配置 API 密钥：${error.message}。请先前往设置保存密钥。`;
    case "RUN_ALREADY_ACTIVE":
      return `当前会话仍在生成中：${error.message}。请等待完成或先停止生成。`;
    case "PROVIDER_ERROR":
      return error.retryable
        ? `模型服务请求失败（可重试）：${error.message}`
        : `模型服务请求失败：${error.message}`;
    case "CREDENTIAL_ERROR":
      return `系统钥匙串访问失败：${error.message}。请检查系统钥匙串权限后重试。`;
    default:
      return error.message;
  }
}

function streamingLabel(message: ChatMessage): string {
  return message.content.length === 0 && message.isThinking ? "正在思考" : "正在生成";
}

// 运行态胶囊优先展示正在执行的工具动作，没有工具在跑时回落为“正在思考/正在生成”。
function capsuleSummary(message: ChatMessage): string {
  const steps = message.steps ?? [];
  if (message.status === "streaming") {
    return describeRunningAction(steps) ?? streamingLabel(message);
  }
  return formatStepSummary(steps, message.status, message.usage);
}

interface EmptyStateProps {
  isDesktop: boolean;
  runtimeStatus: RuntimeStatusDto | null;
  runtimeLoading: boolean;
  runtimeError: IpcError | null;
  sessionLoading: boolean;
  onOpenSettings: () => void;
}

function ChatEmptyState({
  isDesktop,
  runtimeStatus,
  runtimeLoading,
  runtimeError,
  sessionLoading,
  onOpenSettings,
}: EmptyStateProps) {
  if (!isDesktop) {
    return (
      <div className="flex flex-1 flex-col items-center justify-center px-6 py-12 text-center">
        <Monitor size={24} strokeWidth={1.6} aria-hidden className="text-fg-tertiary" />
        <h1 className="mt-3 text-heading text-fg">当前为浏览器预览模式</h1>
        <p role="status" className="mt-1.5 max-w-[420px] text-ui text-balance text-fg-secondary">
          未检测到桌面端 Tauri 运行时，模型对话与系统钥匙串仅在桌面应用中可用。你仍可查看设置与切换亮暗外观。
        </p>
        <Button variant="outline" className="mt-4 h-8 px-3.5" onClick={onOpenSettings}>
          打开设置
        </Button>
      </div>
    );
  }

  if (runtimeLoading && !runtimeStatus) {
    return (
      <div className="flex flex-1 flex-col items-center justify-center px-6 py-12 text-center">
        <MessageSquare size={24} strokeWidth={1.6} aria-hidden className="text-fg-tertiary" />
        <h1 className="mt-3 text-heading text-fg">正在连接桌面运行时</h1>
        <p role="status" className="mt-1.5 text-ui text-fg-secondary">
          正在读取模型配置与钥匙串状态
        </p>
      </div>
    );
  }

  if (sessionLoading) {
    return (
      <div className="flex flex-1 flex-col items-center justify-center px-6 py-12 text-center">
        <MessageSquare size={24} strokeWidth={1.6} aria-hidden className="text-fg-tertiary" />
        <h1 className="mt-3 text-heading text-fg">正在加载会话</h1>
        <p role="status" className="mt-1.5 text-ui text-fg-secondary">
          正在从本地数据库读取历史消息
        </p>
      </div>
    );
  }

  if (runtimeError && !runtimeStatus) {
    return (
      <div className="flex flex-1 flex-col items-center justify-center px-6 py-12 text-center">
        <MessageSquare size={24} strokeWidth={1.6} aria-hidden className="text-fg-tertiary" />
        <h1 className="mt-3 text-heading text-fg">无法读取运行时状态</h1>
        <div role="alert" className="mt-3 max-w-[440px] rounded-sm bg-danger-soft px-3 py-2 text-ui text-danger">
          {runtimeError.message}
        </div>
      </div>
    );
  }

  if (runtimeStatus && !runtimeStatus.apiKeyConfigured) {
    return (
      <div className="flex flex-1 flex-col items-center justify-center px-6 py-12 text-center">
        <KeyRound size={24} strokeWidth={1.6} aria-hidden className="text-fg-tertiary" />
        <h1 className="mt-3 text-heading text-fg">尚未配置 API 密钥</h1>
        <p className="mt-1.5 max-w-[420px] text-ui text-balance text-fg-secondary">
          前往设置配置 Anthropic 密钥并存入系统钥匙串后，即可发起多轮流式对话。
        </p>
        <Button variant="outline" className="mt-4 h-8 px-3.5" onClick={onOpenSettings}>
          前往设置
        </Button>
      </div>
    );
  }

  return (
    <div className="flex flex-1 flex-col items-center justify-center px-6 py-12 text-center">
      <MessageSquare size={24} strokeWidth={1.6} aria-hidden className="text-fg-tertiary" />
      <h1 className="mt-3 text-heading text-fg">开始新对话</h1>
      <p className="mt-1.5 max-w-[420px] text-ui text-balance text-fg-secondary">
        当前模型为 {runtimeStatus?.model ?? "claude-sonnet-4-5"}，在下方输入问题开始对话。
      </p>
    </div>
  );
}

// 主画布对话流与悬浮输入舱（patterns.md 第 3、6、8 节）。
export function ChatWorkspace({
  isDesktop,
  runtimeStatus,
  runtimeLoading,
  runtimeError,
  sessionLoading = false,
  messages,
  draft,
  isStreaming,
  chatError,
  onDraftChange,
  onSend,
  onStop,
  onOpenSettings,
}: ChatWorkspaceProps) {
  const canSend = isDesktop && !isStreaming && !sessionLoading && draft.trim() !== "";
  const modelLabel = runtimeStatus?.model ?? "claude-sonnet-4-5";

  function handleSubmit(event: FormEvent<HTMLFormElement>) {
    event.preventDefault();
    if (canSend) {
      onSend();
    }
  }

  function handleKeyDown(event: KeyboardEvent<HTMLTextAreaElement>) {
    if (event.key === "Escape" && isStreaming) {
      event.preventDefault();
      event.stopPropagation();
      onStop();
      return;
    }
    if (event.key === "Enter" && !event.shiftKey && !event.nativeEvent.isComposing) {
      event.preventDefault();
      if (canSend) {
        onSend();
      }
    }
  }

  return (
    <div className="flex flex-1 flex-col">
      {messages.length === 0 ? (
        <ChatEmptyState
          isDesktop={isDesktop}
          runtimeStatus={runtimeStatus}
          runtimeLoading={runtimeLoading}
          runtimeError={runtimeError}
          sessionLoading={sessionLoading}
          onOpenSettings={onOpenSettings}
        />
      ) : (
        <div
          aria-label="对话记录"
          className="mx-auto flex w-full max-w-[680px] flex-1 flex-col gap-7 px-6 pt-6 pb-8"
        >
          {messages.map((message) =>
            message.role === "user" ? (
              <div key={message.id} data-message-role="user" className="flex justify-end">
                <div className="max-w-[78%] space-y-3 rounded-lg bg-surface-subtle px-4 py-2.5 text-body text-fg">
                  {renderParagraphs(message.content)}
                </div>
              </div>
            ) : (
              <article
                key={message.id}
                data-message-role="assistant"
                className="space-y-3 text-body text-fg"
              >
                {message.steps && message.steps.length > 0 && (
                  <StepTimeline
                    steps={message.steps}
                    summary={capsuleSummary(message)}
                    running={message.status === "streaming"}
                  />
                )}
                {message.content.length > 0 && renderParagraphs(message.content)}
                {message.status === "streaming" && (message.steps?.length ?? 0) === 0 && (
                  <p
                    role="status"
                    className="flex items-center gap-2 text-ui text-fg-secondary"
                  >
                    <span
                      className="size-1.5 rounded-full bg-fg-secondary animate-breathe"
                      aria-hidden
                    />
                    <span>{streamingLabel(message)}</span>
                  </p>
                )}
                {message.status === "cancelled" && (
                  <p className="text-meta text-fg-secondary">已停止生成</p>
                )}
                {message.status === "max_steps_exceeded" && (
                  <p className="text-meta text-fg-secondary">已达到单轮最大步数上限</p>
                )}
                {message.status === "failed" && message.content.length === 0 && (
                  <p className="text-meta text-fg-secondary">本次回复未完成</p>
                )}
              </article>
            ),
          )}
        </div>
      )}

      <div className="sticky bottom-4 z-10 mx-auto w-full max-w-[680px] px-6 pt-2">
        {chatError && (
          <div
            role="alert"
            className="mb-2 flex items-center justify-between gap-3 rounded-sm bg-danger-soft px-3 py-2 text-ui text-danger"
          >
            <span className="min-w-0 flex-1 break-words">{formatErrorHint(chatError)}</span>
            {(chatError.code === "MISSING_API_KEY" || chatError.code === "CREDENTIAL_ERROR") && (
              <Button variant="outline" className="h-7 shrink-0 px-2.5" onClick={onOpenSettings}>
                前往设置
              </Button>
            )}
          </div>
        )}

        <form
          onSubmit={handleSubmit}
          className="rounded-lg bg-surface-raised px-3.5 pt-3 pb-2.5 shadow-composer focus-within:ring-1 focus-within:ring-accent"
        >
          <textarea
            aria-label="输入消息"
            rows={1}
            value={draft}
            onChange={(event) => onDraftChange(event.target.value)}
            onKeyDown={handleKeyDown}
            placeholder={
              isDesktop ? "输入消息，Enter 发送，Shift+Enter 换行" : "桌面端运行时连接后可发送消息"
            }
            className="block max-h-[200px] min-h-11 w-full resize-none bg-transparent text-body text-fg outline-none field-sizing-content placeholder:text-fg-tertiary"
          />
          <div className="mt-1.5 flex items-center gap-1">
            <Button
              aria-label={`模型配置：${modelLabel}`}
              className="-ml-1.5 h-7 gap-1 px-2"
              onClick={onOpenSettings}
            >
              <span className="max-w-[240px] truncate">{modelLabel}</span>
              <ChevronDown size={14} strokeWidth={1.6} aria-hidden />
            </Button>
            {isStreaming ? (
              <Button
                variant="ink"
                aria-label="停止生成"
                className="ml-auto size-8 rounded-full"
                onClick={onStop}
              >
                <Square size={12} strokeWidth={1.6} aria-hidden className="fill-current" />
              </Button>
            ) : (
              <Button
                type="submit"
                variant="ink"
                aria-label="发送"
                disabled={!canSend}
                className="ml-auto size-8 rounded-full"
              >
                <ArrowUp size={16} strokeWidth={1.6} aria-hidden />
              </Button>
            )}
          </div>
        </form>
      </div>
    </div>
  );
}
