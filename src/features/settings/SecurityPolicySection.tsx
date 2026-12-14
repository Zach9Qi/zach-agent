import { useEffect, useRef, useState } from "react";

import { matchesQuery, tokenizeQuery } from "@/lib/search-query";
import { normalizeIpcError } from "@/services/chat";
import type { ApprovalMode, IpcError } from "@/types/ipc-common";
import type {
  RevokeWorkspaceTrustInput,
  SaveSecurityPolicyInput,
  SecurityPolicyDto,
  SetWorkspaceContentTrustInput,
  WorkspaceTrustEntryDto,
} from "@/types/ipc-policy";

import {
  applyPolicyMutation,
  DEFAULT_APPROVAL_MODE,
  foldPolicyMutations,
  foldWorkspaceTrustMutations,
  formatRevokeTargetKey,
  type SecurityPolicyMutation,
} from "./security-policy-draft";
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
  onSetWorkspaceContentTrust?: (
    input: SetWorkspaceContentTrustInput,
  ) => Promise<SecurityPolicyDto>;
}

type ErrorSource = "mode" | "protectedPaths" | "trust";
type SectionErrors = Partial<Record<ErrorSource, IpcError>>;

interface QueuedMutation {
  mutation: SecurityPolicyMutation;
  source: ErrorSource;
}

function toSavePolicyInput(policy: SecurityPolicyDto | null): SaveSecurityPolicyInput {
  return {
    defaultMode: policy?.defaultMode ?? DEFAULT_APPROVAL_MODE,
    protectedPaths: [...(policy?.protectedPaths ?? [])],
  };
}

function clearSourceError(prev: SectionErrors, source: ErrorSource): SectionErrors {
  if (!prev[source]) return prev;
  return Object.fromEntries(
    Object.entries(prev).filter(([key]) => key !== source),
  ) as SectionErrors;
}

export function SecurityPolicySection({
  isDesktop,
  policy,
  policyLoading,
  policyError,
  searchQuery = "",
  onSavePolicy,
  onRevokeWorkspaceTrust,
  onSetWorkspaceContentTrust,
}: SecurityPolicySectionProps) {
  const [optimisticPolicy, setOptimisticPolicy] = useState<SaveSecurityPolicyInput | null>(null);
  const [optimisticWorkspaceTrust, setOptimisticWorkspaceTrust] = useState<Record<
    string,
    WorkspaceTrustEntryDto
  > | null>(null);
  const [committedPolicyOverride, setCommittedPolicyOverride] = useState<{
    baseProp: SecurityPolicyDto | null;
    value: SaveSecurityPolicyInput;
  } | null>(null);
  const [committedTrustOverride, setCommittedTrustOverride] = useState<{
    baseProp: SecurityPolicyDto | null;
    workspaceTrust: Record<string, WorkspaceTrustEntryDto>;
  } | null>(null);
  const [revokingTargetKey, setRevokingTargetKey] = useState<string | null>(null);
  const [errors, setErrors] = useState<SectionErrors>({});

  const activeCommittedPolicy =
    committedPolicyOverride && committedPolicyOverride.baseProp === policy
      ? committedPolicyOverride.value
      : null;
  const activeCommittedTrust =
    committedTrustOverride && committedTrustOverride.baseProp === policy
      ? committedTrustOverride.workspaceTrust
      : null;

  const mountedRef = useRef(true);
  const queueRef = useRef<{
    running: boolean;
    active: QueuedMutation | null;
    items: QueuedMutation[];
    committedPolicy: SaveSecurityPolicyInput | null;
    committedWorkspaceTrust: Record<string, WorkspaceTrustEntryDto> | null;
    lastPolicyProp: SecurityPolicyDto | null;
  }>({
    running: false,
    active: null,
    items: [],
    committedPolicy: policy ? toSavePolicyInput(policy) : null,
    committedWorkspaceTrust: policy ? policy.workspaceTrust : null,
    lastPolicyProp: policy,
  });
  const callbacksRef = useRef({
    policy,
    onSavePolicy,
    onRevokeWorkspaceTrust,
    onSetWorkspaceContentTrust,
  });

  useEffect(() => {
    callbacksRef.current = {
      policy,
      onSavePolicy,
      onRevokeWorkspaceTrust,
      onSetWorkspaceContentTrust,
    };
    if (queueRef.current.lastPolicyProp !== policy) {
      queueRef.current.lastPolicyProp = policy;
      queueRef.current.committedPolicy = policy ? toSavePolicyInput(policy) : null;
      queueRef.current.committedWorkspaceTrust = policy ? policy.workspaceTrust : null;
    }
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
  const workspaceTrust =
    optimisticWorkspaceTrust ?? activeCommittedTrust ?? policy?.workspaceTrust ?? {};
  const workspaceTrustEntries = Object.entries(workspaceTrust);

  function getCommittedBase(): SaveSecurityPolicyInput {
    return (
      queueRef.current.committedPolicy ?? toSavePolicyInput(callbacksRef.current.policy)
    );
  }

  function getCommittedTrustBase(): Record<string, WorkspaceTrustEntryDto> {
    return (
      queueRef.current.committedWorkspaceTrust ?? callbacksRef.current.policy?.workspaceTrust ?? {}
    );
  }

  function syncOptimisticFromQueue() {
    const queue = queueRef.current;
    const pendingList: SecurityPolicyMutation[] = [];
    if (queue.active) pendingList.push(queue.active.mutation);
    for (const item of queue.items) pendingList.push(item.mutation);

    if (pendingList.length === 0) {
      setOptimisticPolicy(null);
      setOptimisticWorkspaceTrust(null);
      return;
    }
    setOptimisticPolicy(foldPolicyMutations(getCommittedBase(), pendingList));
    const hasContentTrustMutation = pendingList.some(
      (mutation) => mutation.kind === "set_content_trust",
    );
    setOptimisticWorkspaceTrust(
      hasContentTrustMutation
        ? foldWorkspaceTrustMutations(getCommittedTrustBase(), pendingList)
        : null,
    );
  }

  function findNextRevokeKey(): string | null {
    const queue = queueRef.current;
    if (queue.active?.mutation.kind === "revoke_trust") {
      return formatRevokeTargetKey(queue.active.mutation.input);
    }
    const queuedRevoke = queue.items.find((item) => item.mutation.kind === "revoke_trust");
    if (queuedRevoke?.mutation.kind === "revoke_trust") {
      return formatRevokeTargetKey(queuedRevoke.mutation.input);
    }
    return null;
  }

  function enqueueMutation(entry: QueuedMutation) {
    if (!policyReady) return;
    const queue = queueRef.current;

    if (!queue.running && queue.items.length === 0) {
      setErrors({});
    } else {
      setErrors((prev) => clearSourceError(prev, entry.source));
    }

    // 连续调整默认权限模式尚未出队时仅保留最后一次目标模式，避免无意义的中间落盘。
    const tail = queue.items[queue.items.length - 1];
    if (entry.mutation.kind === "mode" && tail?.mutation.kind === "mode") {
      queue.items[queue.items.length - 1] = entry;
    } else {
      queue.items.push(entry);
    }

    if (entry.mutation.kind === "revoke_trust") {
      const revokeKey = formatRevokeTargetKey(entry.mutation.input);
      setRevokingTargetKey((prev) => prev ?? revokeKey);
    }

    if (queue.running) {
      syncOptimisticFromQueue();
      return;
    }

    queue.running = true;
    void (async () => {
      try {
        while (queue.items.length > 0) {
          const next = queue.items.shift();
          if (!next) break;
          queue.active = next;
          syncOptimisticFromQueue();

          if (next.mutation.kind === "revoke_trust") {
            const targetKey = formatRevokeTargetKey(next.mutation.input);
            setRevokingTargetKey(targetKey);
            const revokeFn = callbacksRef.current.onRevokeWorkspaceTrust;
            if (!revokeFn) {
              queue.active = null;
              continue;
            }
            try {
              const updated = await revokeFn(next.mutation.input);
              if (!mountedRef.current) return;
              if (updated && typeof updated === "object" && "workspaceTrust" in updated) {
                queue.committedWorkspaceTrust = updated.workspaceTrust;
                setCommittedTrustOverride({
                  baseProp: callbacksRef.current.policy,
                  workspaceTrust: updated.workspaceTrust,
                });
              }
              setErrors((prev) => clearSourceError(prev, "trust"));
            } catch (error) {
              if (!mountedRef.current) return;
              const normalized = normalizeIpcError(error);
              setErrors((prev) => ({ ...prev, trust: normalized }));
            } finally {
              queue.active = null;
              if (mountedRef.current) {
                setRevokingTargetKey(findNextRevokeKey());
                syncOptimisticFromQueue();
              }
            }
            continue;
          }

          if (next.mutation.kind === "set_content_trust") {
            const setContentTrustFn = callbacksRef.current.onSetWorkspaceContentTrust;
            if (!setContentTrustFn) {
              queue.active = null;
              if (mountedRef.current) {
                syncOptimisticFromQueue();
              }
              continue;
            }
            try {
              const updated = await setContentTrustFn(next.mutation.input);
              if (!mountedRef.current) return;
              if (updated && typeof updated === "object" && "workspaceTrust" in updated) {
                queue.committedWorkspaceTrust = updated.workspaceTrust;
                setCommittedTrustOverride({
                  baseProp: callbacksRef.current.policy,
                  workspaceTrust: updated.workspaceTrust,
                });
              }
              setErrors((prev) => clearSourceError(prev, "trust"));
            } catch (error) {
              if (!mountedRef.current) return;
              const normalized = normalizeIpcError(error);
              setErrors((prev) => ({ ...prev, trust: normalized }));
            } finally {
              queue.active = null;
              if (mountedRef.current) {
                syncOptimisticFromQueue();
              }
            }
            continue;
          }

          const payload = applyPolicyMutation(getCommittedBase(), next.mutation);
          try {
            await callbacksRef.current.onSavePolicy(payload);
            if (!mountedRef.current) return;
            queue.committedPolicy = payload;
            setCommittedPolicyOverride({
              baseProp: callbacksRef.current.policy,
              value: payload,
            });
            setErrors((prev) => clearSourceError(prev, next.source));
          } catch (error) {
            if (!mountedRef.current) return;
            const normalized = normalizeIpcError(error);
            setErrors((prev) => ({ ...prev, [next.source]: normalized }));
          } finally {
            queue.active = null;
            if (mountedRef.current) {
              syncOptimisticFromQueue();
            }
          }
        }
      } finally {
        queue.active = null;
        queue.running = false;
        if (mountedRef.current) {
          setOptimisticPolicy(null);
          setOptimisticWorkspaceTrust(null);
          setRevokingTargetKey(null);
        }
      }
    })();
  }

  function handleDefaultModeChange(nextMode: ApprovalMode) {
    enqueueMutation({
      mutation: { kind: "mode", defaultMode: nextMode },
      source: "mode",
    });
  }

  function handleAddProtectedPath(pattern: string) {
    if (protectedPaths.includes(pattern)) return;
    enqueueMutation({
      mutation: { kind: "add_path", pattern },
      source: "protectedPaths",
    });
  }

  function handleRemoveProtectedPath(pattern: string) {
    enqueueMutation({
      mutation: { kind: "remove_path", pattern },
      source: "protectedPaths",
    });
  }

  function handleResetProtectedPaths() {
    if (defaultProtectedPaths.length === 0) return;
    enqueueMutation({
      mutation: { kind: "reset_paths", defaultPaths: defaultProtectedPaths },
      source: "protectedPaths",
    });
  }

  function handleRevokeTrust(input: RevokeWorkspaceTrustInput) {
    if (!onRevokeWorkspaceTrust || revokingTargetKey !== null) return;
    enqueueMutation({
      mutation: { kind: "revoke_trust", input },
      source: "trust",
    });
  }

  function handleSetContentTrust(input: SetWorkspaceContentTrustInput) {
    if (!onSetWorkspaceContentTrust || revokingTargetKey !== null) return;
    enqueueMutation({
      mutation: { kind: "set_content_trust", input },
      source: "trust",
    });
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
          error={errors.mode ?? null}
          onModeChange={handleDefaultModeChange}
        />
      )}

      {protectedPathsGroupHit && (
        <SecurityProtectedPathsGroup
          patterns={protectedPaths}
          defaultPatterns={defaultProtectedPaths}
          disabled={!policyReady}
          statusNote={!modeGroupHit ? statusNote : null}
          error={errors.protectedPaths ?? null}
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
          canSetContentTrust={Boolean(onSetWorkspaceContentTrust)}
          error={errors.trust ?? null}
          onRevoke={handleRevokeTrust}
          onSetContentTrust={handleSetContentTrust}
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
