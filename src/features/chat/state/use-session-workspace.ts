import { useCallback, useEffect, useMemo, useRef, useState } from "react";

import { areWorkspacePathsEquivalent } from "@/lib/workspace-path";
import { normalizeIpcError, pickWorkspaceDirectory, setSessionWorkspace } from "@/services/chat";
import { resolveWorkspaceContentTrust } from "@/shared/workspace-trust";
import type { SessionSummaryDto } from "@/types/ipc-chat";
import type { IpcError } from "@/types/ipc-common";
import type { SecurityPolicyDto } from "@/types/ipc-policy";

import type { WorkspaceCoordPort } from "./chat-coordinator";
import { computeRecentWorkspaces } from "./session-helpers";

export interface UseSessionWorkspaceOptions {
  isDesktop: boolean;
  sessions: readonly SessionSummaryDto[];
  activeSessionId: string | null;
  coord: WorkspaceCoordPort;
  securityPolicy?: SecurityPolicyDto | null;
  onWorkspacePersisted: (updated: SessionSummaryDto) => void;
  onWorkspacePersistError: (sessionId: string, error: IpcError) => void;
  onClearNewSessionWorkspaceError: () => void;
}

export function useSessionWorkspace({
  isDesktop,
  sessions,
  activeSessionId,
  coord,
  securityPolicy,
  onWorkspacePersisted,
  onWorkspacePersistError,
  onClearNewSessionWorkspaceError,
}: UseSessionWorkspaceOptions) {
  const [pendingNewWorkspace, setPendingNewWorkspace] = useState<string | null>(null);
  const [pickedWorkspaces, setPickedWorkspaces] = useState<string[]>([]);
  const [workspaceSaving, setWorkspaceSaving] = useState(false);
  const [workspaceError, setWorkspaceError] = useState<IpcError | null>(null);
  const [pendingTrustPromptRoot, setPendingTrustPromptRoot] = useState<string | null>(null);

  const mountedRef = useRef(true);
  const pendingNewWorkspaceRef = useRef<string | null>(null);
  const workspaceSavingRef = useRef(false);
  const securityPolicyRef = useRef<SecurityPolicyDto | null | undefined>(securityPolicy);

  useEffect(() => {
    securityPolicyRef.current = securityPolicy;
  }, [securityPolicy]);

  useEffect(() => {
    mountedRef.current = true;
    return () => {
      mountedRef.current = false;
    };
  }, []);

  const rememberWorkspace = useCallback((path: string) => {
    setPickedWorkspaces((prev) => [path, ...prev.filter((item) => item !== path)]);
  }, []);

  const dismissTrustPrompt = useCallback(() => {
    setPendingTrustPromptRoot(null);
  }, []);

  const maybeQueueTrustPrompt = useCallback((boundRoot: string | null) => {
    if (!boundRoot) {
      setPendingTrustPromptRoot(null);
      return;
    }
    const status = resolveWorkspaceContentTrust(securityPolicyRef.current ?? null, boundRoot);
    setPendingTrustPromptRoot(status.status === "undecided" ? boundRoot : null);
  }, []);

  const resetPendingWorkspace = useCallback(() => {
    pendingNewWorkspaceRef.current = null;
    setPendingNewWorkspace(null);
    setWorkspaceError(null);
    setPendingTrustPromptRoot(null);
  }, []);

  const clearWorkspaceError = useCallback(() => {
    setWorkspaceError(null);
  }, []);

  const isWorkspaceSaving = useCallback(() => workspaceSavingRef.current, []);
  const getPendingNewWorkspace = useCallback(() => pendingNewWorkspaceRef.current, []);

  async function applyWorkspaceChange(nextPath: string | null): Promise<boolean> {
    if (!isDesktop || workspaceSavingRef.current) return false;
    coord.markUserActed();
    const targetSessionId = coord.getActiveSessionId();
    if (coord.isCurrentViewRunning()) return false;

    if (targetSessionId === null) {
      pendingNewWorkspaceRef.current = nextPath;
      setPendingNewWorkspace(nextPath);
      if (nextPath !== null) {
        rememberWorkspace(nextPath);
      }
      setWorkspaceError(null);
      onClearNewSessionWorkspaceError();
      maybeQueueTrustPrompt(nextPath);
      return true;
    }

    workspaceSavingRef.current = true;
    setWorkspaceSaving(true);
    setWorkspaceError(null);
    try {
      const updated = await setSessionWorkspace({
        sessionId: targetSessionId,
        workspaceRoot: nextPath,
      });
      if (!mountedRef.current) return false;
      if (updated.workspaceRoot) {
        rememberWorkspace(updated.workspaceRoot);
      }
      onWorkspacePersisted(updated);
      if (coord.isActiveSession(targetSessionId)) {
        maybeQueueTrustPrompt(updated.workspaceRoot ?? nextPath);
      }
      return true;
    } catch (error: unknown) {
      if (mountedRef.current) {
        const normalized = normalizeIpcError(error);
        if (coord.isActiveSession(targetSessionId)) {
          setWorkspaceError(normalized);
        }
        onWorkspacePersistError(targetSessionId, normalized);
      }
      return false;
    } finally {
      workspaceSavingRef.current = false;
      if (mountedRef.current) {
        setWorkspaceSaving(false);
      }
    }
  }

  async function handlePickWorkspace(): Promise<boolean> {
    if (!isDesktop || workspaceSavingRef.current) return false;
    setWorkspaceError(null);
    try {
      const selected = await pickWorkspaceDirectory();
      if (!mountedRef.current || selected === null) return false;
      return await applyWorkspaceChange(selected);
    } catch (error: unknown) {
      if (mountedRef.current) {
        setWorkspaceError(normalizeIpcError(error));
      }
      return false;
    }
  }

  async function handleSelectWorkspace(path: string): Promise<boolean> {
    const trimmed = path.trim();
    if (trimmed === "") return false;
    return applyWorkspaceChange(trimmed);
  }

  async function handleClearWorkspace(): Promise<boolean> {
    return applyWorkspaceChange(null);
  }

  const currentSessionSummary = activeSessionId
    ? sessions.find((item) => item.id === activeSessionId)
    : undefined;
  const currentWorkspaceRoot =
    activeSessionId === null ? pendingNewWorkspace : (currentSessionSummary?.workspaceRoot ?? null);

  const recentWorkspaces = useMemo(
    () => computeRecentWorkspaces(pickedWorkspaces, sessions),
    [pickedWorkspaces, sessions],
  );

  const activeTrustPromptRoot =
    pendingTrustPromptRoot !== null &&
    currentWorkspaceRoot !== null &&
    areWorkspacePathsEquivalent(currentWorkspaceRoot, pendingTrustPromptRoot) &&
    resolveWorkspaceContentTrust(securityPolicy ?? null, pendingTrustPromptRoot).status === "undecided"
      ? pendingTrustPromptRoot
      : null;

  return {
    currentWorkspaceRoot,
    recentWorkspaces,
    workspaceSaving,
    workspaceError,
    activeTrustPromptRoot,
    isWorkspaceSaving,
    getPendingNewWorkspace,
    resetPendingWorkspace,
    clearWorkspaceError,
    dismissTrustPrompt,
    handlePickWorkspace,
    handleSelectWorkspace,
    handleClearWorkspace,
  };
}
