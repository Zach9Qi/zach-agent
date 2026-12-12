import { useEffect, useRef, useState } from "react";

import { matchesQuery, tokenizeQuery } from "@/lib/search-query";
import { normalizeIpcError } from "@/services/chat";
import type { ApprovalMode, IpcError } from "@/types/ipc-common";
import type {
  RevokeWorkspaceTrustInput,
  SaveSecurityPolicyInput,
  SecurityPolicyDto,
  WorkspaceTrustEntryDto,
} from "@/types/ipc-policy";

import { DEFAULT_APPROVAL_MODE, formatRevokeTargetKey } from "./security-policy-draft";
import { SecurityDefaultModeGroup } from "./SecurityDefaultModeGroup";
import { SecurityProtectedPathsGroup } from "./SecurityProtectedPathsGroup";
import { SecurityWorkspaceTrustGroup } from "./SecurityWorkspaceTrustGroup";
import {
  SECURITY_MODE_KEYWORDS,
  SECURITY_PROTECTED_PATHS_KEYWORDS,
  SECURITY_WORKSPACE_TRUST_KEYWORDS,
  workspaceTrustEntryMatchesQuery,
} from "./settings-index";

export interface SecurityPolicySectionProps {
  isDesktop: boolean;
  policy: SecurityPolicyDto | null;
  policyLoading: boolean;
  policyError: IpcError | null;
  searchQuery?: string;
  onSavePolicy: (input: SaveSecurityPolicyInput) => Promise<void>;
  onRevokeWorkspaceTrust?: (input: RevokeWorkspaceTrustInput) => Promise<SecurityPolicyDto>;
}

type ErrorSource = "mode" | "protectedPaths" | "trust";

interface PendingSaveTask {
  input: SaveSecurityPolicyInput;
  source: "mode" | "protectedPaths";
}

export function SecurityPolicySection({
  isDesktop,
  policy,
  policyLoading,
  policyError,
  searchQuery = "",
  onSavePolicy,
  onRevokeWorkspaceTrust,
}: SecurityPolicySectionProps) {
  const [optimisticPolicy, setOptimisticPolicy] = useState<SaveSecurityPolicyInput | null>(null);
  const [committedPolicyOverride, setCommittedPolicyOverride] = useState<{
    baseProp: SecurityPolicyDto | null;
    value: SaveSecurityPolicyInput;
  } | null>(null);
  const [committedTrustOverride, setCommittedTrustOverride] = useState<{
    baseProp: SecurityPolicyDto | null;
    workspaceTrust: Record<string, WorkspaceTrustEntryDto>;
  } | null>(null);
  const [revokingTargetKey, setRevokingTargetKey] = useState<string | null>(null);
  const [errorState, setErrorState] = useState<{ source: ErrorSource; error: IpcError } | null>(null);

  const activeCommittedPolicy =
    committedPolicyOverride && committedPolicyOverride.baseProp === policy
      ? committedPolicyOverride.value
      : null;
  const activeCommittedTrust =
    committedTrustOverride && committedTrustOverride.baseProp === policy
      ? committedTrustOverride.workspaceTrust
      : null;

  const mountedRef = useRef(true);
  const revokingRef = useRef(false);
  const saveQueueRef = useRef<{
    flushing: boolean;
    pending: PendingSaveTask | null;
    latestDraft: SaveSecurityPolicyInput | null;
  }>({
    flushing: false,
    pending: null,
    latestDraft: null,
  });
  const latestDepsRef = useRef({
    policy,
    committedPolicy: activeCommittedPolicy,
    onSavePolicy,
  });

  useEffect(() => {
    latestDepsRef.current = {
      policy,
      committedPolicy: activeCommittedPolicy,
      onSavePolicy,
    };
  });

  useEffect(() => {
    mountedRef.current = true;
    return () => {
      mountedRef.current = false;
    };
  }, []);

  const policyReady = isDesktop && policy !== null;
  const defaultMode: ApprovalMode =
    optimisticPolicy?.defaultMode ??
    activeCommittedPolicy?.defaultMode ??
    policy?.defaultMode ??
    DEFAULT_APPROVAL_MODE;
  const protectedPaths =
    optimisticPolicy?.protectedPaths ??
    activeCommittedPolicy?.protectedPaths ??
    policy?.protectedPaths ??
    [];
  const defaultProtectedPaths = policy?.defaultProtectedPaths ?? [];
  const workspaceTrust = activeCommittedTrust ?? policy?.workspaceTrust ?? {};
  const workspaceTrustEntries = Object.entries(workspaceTrust);

  function snapshotPolicy(): SaveSecurityPolicyInput {
    const queue = saveQueueRef.current;
    const deps = latestDepsRef.current;
    const source = queue.latestDraft ?? deps.committedPolicy ?? deps.policy;
    return {
      defaultMode: source?.defaultMode ?? DEFAULT_APPROVAL_MODE,
      protectedPaths: [...(source?.protectedPaths ?? [])],
    };
  }

  function enqueueAutoSave(
    nextInput: SaveSecurityPolicyInput,
    source: "mode" | "protectedPaths",
  ) {
    if (!policyReady) return;
    const queue = saveQueueRef.current;
    queue.latestDraft = nextInput;
    setOptimisticPolicy(nextInput);
    setErrorState(null);
    queue.pending = { input: nextInput, source };

    if (queue.flushing) return;

    queue.flushing = true;
    void (async () => {
      try {
        while (queue.pending !== null) {
          const nextTask = queue.pending;
          queue.pending = null;
          try {
            await latestDepsRef.current.onSavePolicy(nextTask.input);
            if (!mountedRef.current) return;
            latestDepsRef.current.committedPolicy = nextTask.input;
            setCommittedPolicyOverride({
              baseProp: latestDepsRef.current.policy,
              value: nextTask.input,
            });
            if (queue.pending === null) {
              queue.latestDraft = null;
              setOptimisticPolicy(null);
              setErrorState(null);
            }
          } catch (error) {
            if (!mountedRef.current) return;
            if (queue.pending === null) {
              queue.latestDraft = null;
              setOptimisticPolicy(null);
              setErrorState({
                source: nextTask.source,
                error: normalizeIpcError(error),
              });
            }
          }
        }
      } finally {
        queue.flushing = false;
      }
    })();
  }

  function handleDefaultModeChange(nextMode: ApprovalMode) {
    const current = snapshotPolicy();
    enqueueAutoSave({ ...current, defaultMode: nextMode }, "mode");
  }

  function handleAddProtectedPath(pattern: string) {
    const current = snapshotPolicy();
    if (current.protectedPaths.includes(pattern)) return;
    enqueueAutoSave(
      {
        ...current,
        protectedPaths: [...current.protectedPaths, pattern],
      },
      "protectedPaths",
    );
  }

  function handleRemoveProtectedPath(pattern: string) {
    const current = snapshotPolicy();
    enqueueAutoSave(
      {
        ...current,
        protectedPaths: current.protectedPaths.filter((item) => item !== pattern),
      },
      "protectedPaths",
    );
  }

  function handleResetProtectedPaths() {
    if (defaultProtectedPaths.length === 0) return;
    const current = snapshotPolicy();
    enqueueAutoSave(
      {
        ...current,
        protectedPaths: [...defaultProtectedPaths],
      },
      "protectedPaths",
    );
  }

  async function handleRevokeTrust(input: RevokeWorkspaceTrustInput) {
    if (!policyReady || !onRevokeWorkspaceTrust || revokingRef.current) return;
    revokingRef.current = true;
    setRevokingTargetKey(formatRevokeTargetKey(input));
    setErrorState(null);
    try {
      const updated = await onRevokeWorkspaceTrust(input);
      if (!mountedRef.current) return;
      if (updated && typeof updated === "object" && "workspaceTrust" in updated) {
        setCommittedTrustOverride({
          baseProp: latestDepsRef.current.policy,
          workspaceTrust: updated.workspaceTrust,
        });
      }
    } catch (error) {
      if (mountedRef.current) {
        setErrorState({
          source: "trust",
          error: normalizeIpcError(error),
        });
      }
    } finally {
      revokingRef.current = false;
      if (mountedRef.current) {
        setRevokingTargetKey(null);
      }
    }
  }

  const isSearching = tokenizeQuery(searchQuery).length > 0;
  const modeGroupHit = !isSearching || matchesQuery(searchQuery, SECURITY_MODE_KEYWORDS);
  const protectedPathsGroupHit =
    !isSearching ||
    matchesQuery(searchQuery, SECURITY_PROTECTED_PATHS_KEYWORDS) ||
    protectedPaths.some((pattern) => matchesQuery(searchQuery, pattern));
  const workspaceTrustOverviewHit =
    !isSearching || matchesQuery(searchQuery, SECURITY_WORKSPACE_TRUST_KEYWORDS);
  const visibleWorkspaceTrustEntries = workspaceTrustOverviewHit
    ? workspaceTrustEntries
    : workspaceTrustEntries.filter(([wsKey, entry]) =>
        workspaceTrustEntryMatchesQuery(wsKey, entry, searchQuery),
      );
  const workspaceTrustGroupHit =
    workspaceTrustOverviewHit || visibleWorkspaceTrustEntries.length > 0;

  const statusNote = !isDesktop
    ? "桌面应用中可用"
    : policyLoading && policy === null
      ? "正在读取权限配置"
      : null;

  return (
    <div className="space-y-6">
      {modeGroupHit && (
        <SecurityDefaultModeGroup
          defaultMode={defaultMode}
          disabled={!policyReady}
          statusNote={statusNote}
          error={errorState?.source === "mode" ? errorState.error : null}
          onModeChange={handleDefaultModeChange}
        />
      )}

      {protectedPathsGroupHit && (
        <SecurityProtectedPathsGroup
          patterns={protectedPaths}
          defaultPatterns={defaultProtectedPaths}
          disabled={!policyReady}
          statusNote={!modeGroupHit ? statusNote : null}
          error={errorState?.source === "protectedPaths" ? errorState.error : null}
          onAddPattern={handleAddProtectedPath}
          onRemovePattern={handleRemoveProtectedPath}
          onResetPatterns={handleResetProtectedPaths}
        />
      )}

      {workspaceTrustGroupHit && (
        <SecurityWorkspaceTrustGroup
          entries={visibleWorkspaceTrustEntries}
          disabled={!policyReady}
          statusNote={!modeGroupHit && !protectedPathsGroupHit ? statusNote : null}
          revokingTargetKey={revokingTargetKey}
          canRevoke={Boolean(onRevokeWorkspaceTrust)}
          error={errorState?.source === "trust" ? errorState.error : null}
          onRevoke={(input) => void handleRevokeTrust(input)}
        />
      )}

      {isDesktop && policyError && policy === null && (
        <div role="alert" className="rounded-sm bg-danger-soft px-3 py-2 text-ui text-danger">
          无法读取安全策略：{policyError.message}
        </div>
      )}
    </div>
  );
}
