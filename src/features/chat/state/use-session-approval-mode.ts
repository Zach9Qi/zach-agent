import { useCallback, useEffect, useRef, useState } from "react";

import { normalizeIpcError, setSessionApprovalMode } from "@/services/chat";
import type { SessionSummaryDto } from "@/types/ipc-chat";
import type { ApprovalMode, IpcError } from "@/types/ipc-common";

import type { WorkspaceCoordPort } from "./chat-coordinator";

export interface UseSessionApprovalModeOptions {
  isDesktop: boolean;
  sessions: readonly SessionSummaryDto[];
  activeSessionId: string | null;
  defaultMode: ApprovalMode;
  coord: WorkspaceCoordPort;
  onApprovalModePersisted: (updated: SessionSummaryDto) => void;
}

export function useSessionApprovalMode({
  isDesktop,
  sessions,
  activeSessionId,
  defaultMode,
  coord,
  onApprovalModePersisted,
}: UseSessionApprovalModeOptions) {
  const [pendingNewMode, setPendingNewMode] = useState<ApprovalMode | null>(null);
  const [suggestedNewMode, setSuggestedNewMode] = useState<ApprovalMode | null>(null);
  const [saving, setSaving] = useState(false);
  const [error, setError] = useState<IpcError | null>(null);

  const mountedRef = useRef(true);
  const pendingNewModeRef = useRef<ApprovalMode | null>(null);
  const suggestedNewModeRef = useRef<ApprovalMode | null>(null);
  const savingRef = useRef(false);

  useEffect(() => {
    mountedRef.current = true;
    return () => {
      mountedRef.current = false;
    };
  }, []);

  const resetPendingApprovalMode = useCallback(() => {
    pendingNewModeRef.current = null;
    suggestedNewModeRef.current = null;
    setPendingNewMode(null);
    setSuggestedNewMode(null);
    setError(null);
  }, []);

  const applySuggestedNewMode = useCallback((mode: ApprovalMode | null) => {
    suggestedNewModeRef.current = mode;
    setSuggestedNewMode(mode);
  }, []);

  const clearApprovalModeError = useCallback(() => {
    setError(null);
  }, []);

  const isApprovalModeSaving = useCallback(() => savingRef.current, []);
  const getPendingNewApprovalMode = useCallback(
    () => pendingNewModeRef.current ?? suggestedNewModeRef.current,
    [],
  );
  const hasExplicitNewApprovalMode = useCallback(() => pendingNewModeRef.current !== null, []);

  const selectApprovalMode = useCallback(
    async (nextMode: ApprovalMode): Promise<boolean> => {
      if (!isDesktop || savingRef.current) return false;
      if (coord.isCurrentViewRunning()) return false;
      coord.markUserActed();
      const targetSessionId = coord.getActiveSessionId();

      if (targetSessionId === null) {
        pendingNewModeRef.current = nextMode;
        setPendingNewMode(nextMode);
        setError(null);
        return true;
      }

      savingRef.current = true;
      setSaving(true);
      setError(null);
      try {
        const updated = await setSessionApprovalMode({
          sessionId: targetSessionId,
          approvalMode: nextMode,
        });
        if (!mountedRef.current) return false;
        onApprovalModePersisted(updated);
        return true;
      } catch (err: unknown) {
        if (mountedRef.current && coord.isActiveSession(targetSessionId)) {
          setError(normalizeIpcError(err));
        }
        return false;
      } finally {
        savingRef.current = false;
        if (mountedRef.current) {
          setSaving(false);
        }
      }
    },
    [coord, isDesktop, onApprovalModePersisted],
  );

  const activeSession =
    activeSessionId !== null ? sessions.find((item) => item.id === activeSessionId) : undefined;
  const currentApprovalMode: ApprovalMode =
    activeSessionId === null
      ? (pendingNewMode ?? suggestedNewMode ?? defaultMode)
      : (activeSession?.approvalMode ?? defaultMode);

  return {
    mode: currentApprovalMode,
    saving,
    error,
    onSelect: selectApprovalMode,
    onClearError: clearApprovalModeError,
    isApprovalModeSaving,
    getPendingNewApprovalMode,
    hasExplicitNewApprovalMode,
    applySuggestedNewMode,
    resetPendingApprovalMode,
  };
}
