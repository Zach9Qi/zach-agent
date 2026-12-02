import { ArrowLeft } from "lucide-react";
import { lazy, Suspense, useCallback, useEffect, useRef, useState } from "react";

import { AppInfoPanel } from "@/features/app-info/AppInfoPanel";
import { ChatWorkspace } from "@/features/chat/ChatWorkspace";
import { SettingsView } from "@/features/settings/SettingsView";
import { Sidebar } from "@/features/window-chrome/Sidebar";
import { TitleBar } from "@/features/window-chrome/TitleBar";
import {
  applyThemePreference,
  readThemePreference,
  saveThemePreference,
  type ThemePreference,
} from "@/lib/theme";
import { Button } from "@/lib/ui/button";
import {
  cancelRun,
  getRuntimeStatus,
  normalizeIpcError,
  saveConnectionConfig,
  sendMessage,
} from "@/services/chat";
import { isTauriDesktop } from "@/services/window";
import type {
  ChatMessage,
  ChatStreamEnvelope,
  IpcError,
  Platform,
  RuntimeStatusDto,
  SaveConnectionConfigInput,
  WorkbenchView,
} from "@/types/chat";

// 生产构建里 import.meta.env.DEV 被替换成 false，整个三元连同动态 import 一起作为死代码删除，
// 样板页不会进 dist。静态 import 能否被摇树取决于模块副作用判断，不可靠（T-006 设计要点）。
const DesignSpecimen = import.meta.env.DEV
  ? lazy(() => import("@/features/design-specimen/DesignSpecimen").then((m) => ({ default: m.DesignSpecimen })))
  : null;

function specimenRequested(): boolean {
  return new URLSearchParams(window.location.search).get("specimen") === "1";
}

function detectFallbackPlatform(): Platform {
  if (typeof navigator !== "undefined" && /Mac/i.test(navigator.userAgent)) {
    return "macos";
  }
  return "windows";
}

function deriveSessionTitle(messages: ChatMessage[]): string {
  const firstUser = messages.find((item) => item.role === "user");
  if (!firstUser) return "新对话";
  const singleLine = firstUser.content.replace(/\s+/g, " ").trim();
  return singleLine.length > 0 ? singleLine : "新对话";
}

function WorkbenchShell() {
  const [isDesktop] = useState<boolean>(() => isTauriDesktop());
  const [theme, setTheme] = useState<ThemePreference>(() => readThemePreference());
  const [view, setView] = useState<WorkbenchView>("chat");
  const [sidebarCollapsed, setSidebarCollapsed] = useState(false);

  const [runtimeStatus, setRuntimeStatus] = useState<RuntimeStatusDto | null>(null);
  const [runtimeLoading, setRuntimeLoading] = useState(isDesktop);
  const [runtimeError, setRuntimeError] = useState<IpcError | null>(null);

  // 对话转录与运行态由顶层常驻持有：切换至“设置”后返回绝不卸载或清空正在进行中与已完成的对话（ADR-0010 第 6 节）。
  const [activeSessionId, setActiveSessionId] = useState<string | null>(null);
  const [activeRunId, setActiveRunId] = useState<string | null>(null);
  const [messages, setMessages] = useState<ChatMessage[]>([]);
  const [draft, setDraft] = useState("");
  const [isStreaming, setIsStreaming] = useState(false);
  const [chatError, setChatError] = useState<IpcError | null>(null);

  const activeSessionIdRef = useRef<string | null>(activeSessionId);
  const activeRunIdRef = useRef<string | null>(activeRunId);
  const isStreamingRef = useRef(isStreaming);
  const cancelRequestedDuringStartRef = useRef(false);
  const generationRef = useRef(0);
  const messageSeqRef = useRef(0);
  const streamControllerRef = useRef<AbortController | null>(null);

  useEffect(() => {
    applyThemePreference(theme);
  }, [theme]);

  useEffect(() => {
    if (!isDesktop) return;
    let active = true;
    getRuntimeStatus().then(
      (status) => {
        if (!active) return;
        setRuntimeStatus(status);
        setRuntimeError(null);
        setRuntimeLoading(false);
      },
      (error: unknown) => {
        if (!active) return;
        setRuntimeError(normalizeIpcError(error));
        setRuntimeLoading(false);
      },
    );
    return () => {
      active = false;
    };
  }, [isDesktop]);

  useEffect(() => {
    return () => {
      generationRef.current += 1;
      streamControllerRef.current?.abort();
      streamControllerRef.current = null;
    };
  }, []);

  const handleStop = useCallback(() => {
    if (!isStreamingRef.current) return;
    const sessionId = activeSessionIdRef.current;
    const runId = activeRunIdRef.current;
    // send_message 尚未返回 ack（首轮 sessionId 为空，或续轮 runId 为空）时先登记延迟取消，待 onAck 拿到真实 runId 后取消。
    if (!sessionId || !runId) {
      cancelRequestedDuringStartRef.current = true;
      return;
    }
    cancelRun({ sessionId, runId }).catch((error: unknown) => {
      setChatError(normalizeIpcError(error));
    });
  }, []);

  useEffect(() => {
    if (!isStreaming || view !== "chat") return;
    const handleKeyDown = (event: KeyboardEvent) => {
      if (event.defaultPrevented) return;
      if (event.key === "Escape") {
        event.preventDefault();
        handleStop();
      }
    };
    window.addEventListener("keydown", handleKeyDown);
    return () => {
      window.removeEventListener("keydown", handleKeyDown);
    };
  }, [isStreaming, view, handleStop]);

  function handleThemeChange(next: ThemePreference) {
    saveThemePreference(next);
    setTheme(next);
  }

  async function handleSaveConfig(input: SaveConnectionConfigInput): Promise<void> {
    const updated = await saveConnectionConfig(input);
    setRuntimeStatus(updated);
    setRuntimeError(null);
    if (updated.apiKeyConfigured) {
      setChatError((prev) => (prev?.code === "MISSING_API_KEY" ? null : prev));
    }
  }

  function handleNewSession() {
    const prevSessionId = activeSessionIdRef.current;
    const prevRunId = activeRunIdRef.current;
    const wasStreaming = isStreamingRef.current;

    // 已绑定 runId 时立即取消；若 send_message 尚在未决阶段（prevRunId 为空），交由下方 Promise.then 在收到 ack 后按精确 runId 取消。
    if (wasStreaming && prevSessionId && prevRunId) {
      cancelRun({ sessionId: prevSessionId, runId: prevRunId }).catch(() => undefined);
    }

    // 递增会话代数并中止旧 Channel 监听，彻底隔离旧 runId 延迟事件。
    generationRef.current += 1;
    streamControllerRef.current?.abort();
    streamControllerRef.current = null;

    activeSessionIdRef.current = null;
    activeRunIdRef.current = null;
    isStreamingRef.current = false;
    cancelRequestedDuringStartRef.current = false;

    setActiveSessionId(null);
    setActiveRunId(null);
    setIsStreaming(false);
    setMessages([]);
    setDraft("");
    setChatError(null);
    setView("chat");
  }

  function handleSend() {
    if (!isDesktop || isStreamingRef.current) return;
    const content = draft.trim();
    if (content === "") return;

    const turnGeneration = generationRef.current;
    const sessionIdForRequest = activeSessionIdRef.current;
    const controller = new AbortController();
    streamControllerRef.current = controller;
    isStreamingRef.current = true;
    cancelRequestedDuringStartRef.current = false;
    setIsStreaming(true);
    setChatError(null);

    const userMessageId = `msg-${++messageSeqRef.current}`;
    const assistantMessageId = `msg-${++messageSeqRef.current}`;
    let ackHandled = false;

    const handleStreamEvent = (envelope: ChatStreamEnvelope) => {
      if (generationRef.current !== turnGeneration) return;
      if (envelope.runId !== activeRunIdRef.current) return;

      switch (envelope.type) {
        case "thinking_delta":
          setMessages((prev) =>
            prev.map((item) =>
              item.id === assistantMessageId ? { ...item, isThinking: true } : item,
            ),
          );
          break;
        case "text_delta":
          setMessages((prev) =>
            prev.map((item) =>
              item.id === assistantMessageId
                ? { ...item, content: item.content + envelope.delta, isThinking: false }
                : item,
            ),
          );
          break;
        case "run_finished": {
          const terminalError =
            envelope.outcome === "failed"
              ? (envelope.error ?? {
                  code: "INTERNAL_ERROR" as const,
                  message: "生成失败，请重试",
                  retryable: false,
                })
              : undefined;

          setMessages((prev) =>
            prev.map((item) =>
              item.id === assistantMessageId
                ? {
                    ...item,
                    status: envelope.outcome,
                    isThinking: false,
                    usage: envelope.usage,
                    ...(terminalError ? { error: terminalError } : {}),
                  }
                : item,
            ),
          );
          if (terminalError) {
            setChatError(terminalError);
          }

          activeRunIdRef.current = null;
          isStreamingRef.current = false;
          cancelRequestedDuringStartRef.current = false;
          if (streamControllerRef.current === controller) {
            streamControllerRef.current = null;
          }
          setActiveRunId(null);
          setIsStreaming(false);
          break;
        }
        case "run_started":
        case "step_started":
        case "step_finished":
          break;
      }
    };

    void sendMessage(
      { sessionId: sessionIdForRequest, content },
      {
        signal: controller.signal,
        onAck(ack) {
          if (generationRef.current !== turnGeneration) return;
          ackHandled = true;
          activeSessionIdRef.current = ack.sessionId;
          activeRunIdRef.current = ack.runId;
          setActiveSessionId(ack.sessionId);
          setActiveRunId(ack.runId);
          setDraft("");
          setMessages((prev) => [
            ...prev,
            { id: userMessageId, role: "user", content },
            {
              id: assistantMessageId,
              role: "assistant",
              content: "",
              status: "streaming",
              runId: ack.runId,
            },
          ]);

          if (cancelRequestedDuringStartRef.current) {
            cancelRequestedDuringStartRef.current = false;
            cancelRun({ sessionId: ack.sessionId, runId: ack.runId }).catch((error: unknown) => {
              setChatError(normalizeIpcError(error));
            });
          }
        },
        onEvent: handleStreamEvent,
      },
    )
      .then((ack) => {
        // invoke 未决期间若用户点击“新建会话”触发了 abort，chat.ts 会跳过 onAck；此处按精确 runId 取消后端孤儿运行且不与已处理的 onAck 重复取消。
        if (!ackHandled && generationRef.current !== turnGeneration) {
          cancelRun({ sessionId: ack.sessionId, runId: ack.runId }).catch(() => undefined);
        }
      })
      .catch((error: unknown) => {
        if (generationRef.current !== turnGeneration) return;
        isStreamingRef.current = false;
        activeRunIdRef.current = null;
        cancelRequestedDuringStartRef.current = false;
        if (streamControllerRef.current === controller) {
          streamControllerRef.current = null;
        }
        setIsStreaming(false);
        setActiveRunId(null);
        setChatError(normalizeIpcError(error));
      });
  }

  const effectivePlatform: Platform | null = runtimeStatus
    ? runtimeStatus.platform
    : isDesktop && runtimeError
      ? detectFallbackPlatform()
      : null;

  const sessionTitle = deriveSessionTitle(messages);
  const headerTitle = view === "settings" ? "设置" : sessionTitle;

  return (
    <div className="flex h-screen overflow-hidden bg-surface-canvas text-fg">
      {!sidebarCollapsed && (
        <Sidebar
          platform={effectivePlatform}
          view={view}
          sessionTitle={sessionTitle}
          onCollapse={() => setSidebarCollapsed(true)}
          onNewSession={handleNewSession}
          onSelectChat={() => setView("chat")}
          onOpenSettings={() => setView("settings")}
        />
      )}
      <div className="relative flex min-w-0 flex-1 flex-col overflow-y-auto bg-surface-canvas">
        <TitleBar
          title={headerTitle}
          platform={effectivePlatform}
          isDesktop={isDesktop}
          sidebarCollapsed={sidebarCollapsed}
          onExpandSidebar={() => setSidebarCollapsed(false)}
          leadingAction={
            view === "settings" ? (
              <Button
                aria-label="返回对话"
                className="h-7 shrink-0 gap-1 px-2"
                onClick={() => setView("chat")}
              >
                <ArrowLeft size={14} strokeWidth={1.6} aria-hidden />
                <span>返回对话</span>
              </Button>
            ) : undefined
          }
        />
        <main className="flex flex-1 flex-col">
          {view === "chat" ? (
            <ChatWorkspace
              isDesktop={isDesktop}
              runtimeStatus={runtimeStatus}
              runtimeLoading={runtimeLoading}
              runtimeError={runtimeError}
              messages={messages}
              draft={draft}
              isStreaming={isStreaming}
              chatError={chatError}
              onDraftChange={setDraft}
              onSend={handleSend}
              onStop={handleStop}
              onOpenSettings={() => setView("settings")}
            />
          ) : (
            <SettingsView
              theme={theme}
              onThemeChange={handleThemeChange}
              isDesktop={isDesktop}
              runtimeStatus={runtimeStatus}
              runtimeLoading={runtimeLoading}
              runtimeError={runtimeError}
              onSaveConfig={handleSaveConfig}
              aboutSlot={<AppInfoPanel runtimeAvailable={isDesktop} />}
            />
          )}
        </main>
      </div>
    </div>
  );
}

export function App() {
  if (DesignSpecimen && specimenRequested()) {
    return (
      <Suspense fallback={null}>
        <DesignSpecimen />
      </Suspense>
    );
  }

  return <WorkbenchShell />;
}
