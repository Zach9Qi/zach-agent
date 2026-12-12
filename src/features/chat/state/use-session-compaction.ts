import { useCallback, useEffect, useRef, useState } from "react";

import { cancelRun, compactSession, normalizeIpcError } from "@/services/chat";
import type { SessionDetailDto } from "@/types/ipc-chat";
import type { CompactionNotice } from "@/types/ui-chat";
import type { WorkbenchView } from "@/types/ui-navigation";

import { validateCompactFocus } from "../compaction/compaction-helpers";
import type { ComposerDraft } from "../composer/slash-commands";
import type { CompactionCoordPort } from "./chat-coordinator";

export interface UseSessionCompactionOptions {
  isDesktop: boolean;
  view: WorkbenchView;
  activeSessionId: string | null;
  coord: CompactionCoordPort;
  hasSessionMessages: (sessionId: string) => boolean;
  isWorkspaceSaving: () => boolean;
  rewindBusy: boolean;
  pinChatToBottom: () => void;
  setSessionCompactionNotice: (sessionId: string, notice: CompactionNotice | null) => void;
  clearSessionDraftIfMatches: (sessionId: string, expectedDraft: ComposerDraft) => void;
  applyCompactionDetail: (detail: SessionDetailDto, notice: CompactionNotice | null) => void;
  refreshSessionsList: () => void;
}

export interface CompactActiveSessionOptions {
  submittedDraft?: ComposerDraft;
}

/**
 * 编排手动会话上下文压缩（`/compact [focus]`）、独占槽位协调与取消交互（T-085 / T-120 / ADR-0025）。
 */
export function useSessionCompaction({
  isDesktop,
  view,
  activeSessionId,
  coord,
  hasSessionMessages,
  isWorkspaceSaving,
  rewindBusy,
  pinChatToBottom,
  setSessionCompactionNotice,
  clearSessionDraftIfMatches,
  applyCompactionDetail,
  refreshSessionsList,
}: UseSessionCompactionOptions) {
  const [compactingSessionIds, setCompactingSessionIds] = useState<ReadonlySet<string>>(
    () => new Set(),
  );
  const [newSessionNotice, setNewSessionNotice] = useState<CompactionNotice | null>(null);
  const mountedRef = useRef(true);

  useEffect(() => {
    mountedRef.current = true;
    return () => {
      mountedRef.current = false;
    };
  }, []);

  const currentIsCompacting =
    activeSessionId !== null && compactingSessionIds.has(activeSessionId);

  const dismissNewSessionNotice = useCallback(() => {
    setNewSessionNotice(null);
  }, []);

  const handleCancelCompaction = useCallback(() => {
    if (!isDesktop || activeSessionId === null) return;
    if (!coord.isSessionCompacting(activeSessionId)) return;
    const targetSessionId = activeSessionId;
    cancelRun({ sessionId: targetSessionId }).catch((error: unknown) => {
      if (mountedRef.current) {
        const normalized = normalizeIpcError(error);
        setSessionCompactionNotice(targetSessionId, {
          tone: "error",
          message: normalized.message,
          errorCode: normalized.code,
        });
      }
    });
  }, [activeSessionId, coord, isDesktop, setSessionCompactionNotice]);

  useEffect(() => {
    if (!currentIsCompacting || view !== "chat") return;
    const handleKeyDown = (event: KeyboardEvent) => {
      if (event.defaultPrevented) return;
      if (event.key === "Escape") {
        event.preventDefault();
        handleCancelCompaction();
      }
    };
    window.addEventListener("keydown", handleKeyDown);
    return () => {
      window.removeEventListener("keydown", handleKeyDown);
    };
  }, [currentIsCompacting, handleCancelCompaction, view]);

  const compactActiveSession = useCallback(
    async (
      rawFocus?: string,
      options?: CompactActiveSessionOptions,
    ): Promise<boolean> => {
      const targetSessionId = activeSessionId;
      if (!isDesktop) {
        const notice: CompactionNotice = {
          tone: "info",
          message: "当前为浏览器预览模式，手动压缩上下文仅在桌面应用中可用",
        };
        if (targetSessionId === null) {
          setNewSessionNotice(notice);
        } else {
          setSessionCompactionNotice(targetSessionId, notice);
        }
        return false;
      }

      if (targetSessionId === null || !hasSessionMessages(targetSessionId)) {
        const notice: CompactionNotice = {
          tone: "info",
          message: "当前对话暂无可压缩的历史消息",
        };
        if (targetSessionId === null) {
          setNewSessionNotice(notice);
        } else {
          setSessionCompactionNotice(targetSessionId, notice);
        }
        return false;
      }

      if (isWorkspaceSaving() || rewindBusy) {
        setSessionCompactionNotice(targetSessionId, {
          tone: "info",
          message: "当前会话正在执行其他操作，请稍后再压缩",
        });
        return false;
      }

      const validatedFocus = validateCompactFocus(rawFocus);
      if (!validatedFocus.ok) {
        setSessionCompactionNotice(targetSessionId, {
          tone: "error",
          message: validatedFocus.message,
          errorCode: "INVALID_INPUT",
        });
        return false;
      }

      if (!coord.tryBeginCompaction(targetSessionId)) {
        setSessionCompactionNotice(targetSessionId, {
          tone: "info",
          message: coord.isSessionCompacting(targetSessionId)
            ? "当前会话正在压缩上下文"
            : "当前会话仍在生成中，请等待完成或停止后再压缩",
        });
        return false;
      }

      setNewSessionNotice(null);
      setSessionCompactionNotice(targetSessionId, null);
      setCompactingSessionIds((prev) => {
        const next = new Set(prev);
        next.add(targetSessionId);
        return next;
      });
      if (coord.isActiveSession(targetSessionId)) {
        pinChatToBottom();
      }

      const submittedDraft = options?.submittedDraft;
      let committed = false;
      try {
        const result = await compactSession({
          sessionId: targetSessionId,
          ...(validatedFocus.value !== undefined ? { focus: validatedFocus.value } : {}),
        });
        committed = true;
        coord.finishCompaction(targetSessionId, true);
        if (!mountedRef.current) return result.status === "compacted";

        if (result.status === "compacted") {
          applyCompactionDetail(result.detail, null);
          if (submittedDraft !== undefined) {
            clearSessionDraftIfMatches(targetSessionId, submittedDraft);
          }
          refreshSessionsList();
          if (coord.isActiveSession(targetSessionId)) {
            pinChatToBottom();
          }
          return true;
        }

        if (result.status === "skipped") {
          applyCompactionDetail(result.detail, {
            tone: "info",
            message: "当前对话历史较短，暂无需压缩",
          });
          if (submittedDraft !== undefined) {
            clearSessionDraftIfMatches(targetSessionId, submittedDraft);
          }
          return false;
        }

        applyCompactionDetail(result.detail, {
          tone: "info",
          message: "已取消上下文压缩",
        });
        return false;
      } catch (error: unknown) {
        coord.finishCompaction(targetSessionId, false);
        if (mountedRef.current) {
          const normalized = normalizeIpcError(error);
          setSessionCompactionNotice(targetSessionId, {
            tone: "error",
            message: normalized.message,
            errorCode: normalized.code,
          });
        }
        return false;
      } finally {
        if (!committed) {
          coord.finishCompaction(targetSessionId, false);
        }
        if (mountedRef.current) {
          setCompactingSessionIds((prev) => {
            if (!prev.has(targetSessionId)) return prev;
            const next = new Set(prev);
            next.delete(targetSessionId);
            return next;
          });
        }
      }
    },
    [
      activeSessionId,
      applyCompactionDetail,
      clearSessionDraftIfMatches,
      coord,
      hasSessionMessages,
      isDesktop,
      rewindBusy,
      isWorkspaceSaving,
      pinChatToBottom,
      refreshSessionsList,
      setSessionCompactionNotice,
    ],
  );

  return {
    compactingSessionIds,
    currentIsCompacting,
    newSessionNotice,
    compactActiveSession,
    handleCancelCompaction,
    dismissNewSessionNotice,
  };
}
