import { useCallback, useEffect, useRef, useState, type RefObject } from "react";

import { isCommittedUserMessage } from "@/features/chat/message-time";
import { normalizeIpcError, previewRewind, rewindSession } from "@/services/chat";
import type { RewindPreviewDto, RewindSessionResultDto } from "@/types/ipc-chat";
import type { IpcError } from "@/types/ipc-common";
import type { ChatMessage } from "@/types/ui-chat";

import type { RunRegistry, SessionCoord } from "./session-helpers";

export interface UseSessionRewindOptions {
  isDesktop: boolean;
  activeSessionId: string | null;
  coordRef: RefObject<SessionCoord>;
  runsRef: RefObject<RunRegistry>;
  setSessionError: (sessionId: string, error: IpcError | null) => void;
  applyRewindResult: (result: RewindSessionResultDto) => void;
}

interface PreviewingTarget {
  sessionId: string;
  messageId: string;
  seq: number;
}

/**
 * 编排用户消息回退预览、确认弹窗与提交后焦点回收（ADR-0023 第 5 节）。
 * 独立承接弹窗与请求态，保持 `useChatSessions` 的 `useState` 数量与职责边界清晰。
 */
export function useSessionRewind({
  isDesktop,
  activeSessionId,
  coordRef,
  runsRef,
  setSessionError,
  applyRewindResult,
}: UseSessionRewindOptions) {
  const [preview, setPreview] = useState<RewindPreviewDto | null>(null);
  const [previewingTarget, setPreviewingTarget] = useState<PreviewingTarget | null>(null);
  const [submitting, setSubmitting] = useState(false);
  const [submitError, setSubmitError] = useState<IpcError | null>(null);
  const [focusComposerSignal, setFocusComposerSignal] = useState(0);

  const mountedRef = useRef(true);
  const previewSeqRef = useRef(0);
  const inFlightPreviewRef = useRef<PreviewingTarget | null>(null);
  const submittingRef = useRef(false);
  const previewErrorSessionRef = useRef<string | null>(null);

  useEffect(() => {
    mountedRef.current = true;
    return () => {
      mountedRef.current = false;
      previewSeqRef.current += 1;
      inFlightPreviewRef.current = null;
    };
  }, []);

  const activePreview =
    preview !== null && preview.sessionId === activeSessionId ? preview : null;
  const isCurrentSessionPreviewing =
    previewingTarget !== null && previewingTarget.sessionId === activeSessionId;

  const resetForSessionChange = useCallback(() => {
    previewSeqRef.current += 1;
    inFlightPreviewRef.current = null;
    setPreviewingTarget(null);
    if (!submittingRef.current) {
      setPreview(null);
      setSubmitError(null);
    }
  }, []);

  const requestRewind = useCallback(
    (message: ChatMessage) => {
      if (!isDesktop) return;
      const coord = coordRef.current;
      const runs = runsRef.current;
      const sessionId = coord.activeSessionId;
      if (!sessionId) return;
      if (
        inFlightPreviewRef.current?.sessionId === sessionId ||
        submittingRef.current ||
        activePreview !== null
      ) {
        return;
      }
      if (runs.activeRuns.has(sessionId)) return;
      if (!isCommittedUserMessage(message)) return;

      const reqSeq = ++previewSeqRef.current;
      const startLoadSeq = coord.loadSeq;
      const target: PreviewingTarget = { sessionId, messageId: message.id, seq: reqSeq };
      inFlightPreviewRef.current = target;
      setPreviewingTarget(target);

      previewRewind({ sessionId, messageId: message.id }).then(
        (result) => {
          if (inFlightPreviewRef.current?.seq === reqSeq) {
            inFlightPreviewRef.current = null;
            if (mountedRef.current) setPreviewingTarget(null);
          }
          if (!mountedRef.current) return;
          if (
            previewSeqRef.current !== reqSeq ||
            coord.activeSessionId !== sessionId ||
            coord.loadSeq !== startLoadSeq ||
            coord.deletedSessionIds.has(sessionId) ||
            runs.activeRuns.has(sessionId)
          ) {
            return;
          }
          if (previewErrorSessionRef.current === sessionId) {
            previewErrorSessionRef.current = null;
            setSessionError(sessionId, null);
          }
          setSubmitError(null);
          setPreview(result);
        },
        (error: unknown) => {
          if (inFlightPreviewRef.current?.seq === reqSeq) {
            inFlightPreviewRef.current = null;
            if (mountedRef.current) setPreviewingTarget(null);
          }
          if (!mountedRef.current) return;
          if (
            previewSeqRef.current !== reqSeq ||
            coord.activeSessionId !== sessionId ||
            coord.loadSeq !== startLoadSeq ||
            coord.deletedSessionIds.has(sessionId) ||
            runs.activeRuns.has(sessionId)
          ) {
            return;
          }
          previewErrorSessionRef.current = sessionId;
          setSessionError(sessionId, normalizeIpcError(error));
        },
      );
    },
    [activePreview, coordRef, isDesktop, runsRef, setSessionError],
  );

  const closeDialog = useCallback(() => {
    if (submittingRef.current) return;
    previewSeqRef.current += 1;
    inFlightPreviewRef.current = null;
    setPreviewingTarget(null);
    setPreview(null);
    setSubmitError(null);
  }, []);

  const confirmRewind = useCallback(() => {
    if (!isDesktop || !activePreview || activePreview.blockedReason || submittingRef.current) {
      return;
    }
    const { sessionId, messageId } = activePreview;
    const coord = coordRef.current;

    submittingRef.current = true;
    setSubmitting(true);
    setSubmitError(null);

    rewindSession({ sessionId, messageId }).then(
      (result) => {
        submittingRef.current = false;
        if (!mountedRef.current) return;
        setSubmitting(false);
        // 同一批状态提交内先替换消息列表（卸载原触发回退按钮）并关闭弹窗，
        // 随后由 ChatWorkspace 的 effect 在 Dialog 卸载清理完成后聚焦输入框。
        applyRewindResult(result);
        if (previewErrorSessionRef.current === sessionId) {
          previewErrorSessionRef.current = null;
        }
        setPreview(null);
        setSubmitError(null);
        if (coord.activeSessionId === sessionId) {
          setFocusComposerSignal((count) => count + 1);
        }
      },
      (error: unknown) => {
        submittingRef.current = false;
        if (!mountedRef.current) return;
        setSubmitting(false);
        setSubmitError(normalizeIpcError(error));
      },
    );
  }, [activePreview, applyRewindResult, coordRef, isDesktop]);

  return {
    preview: activePreview,
    rewindBusy: isCurrentSessionPreviewing || submitting || activePreview !== null,
    submitting,
    submitError,
    focusComposerSignal,
    requestRewind,
    closeDialog,
    confirmRewind,
    resetForSessionChange,
  };
}
