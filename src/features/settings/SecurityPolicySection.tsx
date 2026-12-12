import { useEffect, useRef, useState } from "react";

import { matchesQuery, tokenizeQuery } from "@/lib/search-query";
import { Button } from "@/lib/ui/button";
import { SegmentedControl } from "@/lib/ui/segmented-control";
import { normalizeIpcError } from "@/services/chat";
import { SettingsGroup, SettingsRow } from "@/shared/settings-group";
import type { ApprovalMode, IpcError } from "@/types/ipc-common";
import type {
  RevokeWorkspaceTrustInput,
  SaveSecurityPolicyInput,
  SecurityPolicyDto,
} from "@/types/ipc-policy";

import { APPROVAL_MODE_OPTIONS, DEFAULT_APPROVAL_MODE } from "./security-policy-draft";
import { SecurityDeniedPathsGroup } from "./SecurityDeniedPathsGroup";
import {
  SECURITY_MODE_KEYWORDS,
  SECURITY_PROTECTED_PATHS_KEYWORDS,
  SECURITY_WORKSPACE_TRUST_KEYWORDS,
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
  const [revokingKey, setRevokingKey] = useState<string | null>(null);
  const [saveError, setSaveError] = useState<IpcError | null>(null);

  const mountedRef = useRef(true);
  const flushingRef = useRef(false);
  const pendingNextRef = useRef<SaveSecurityPolicyInput | null>(null);
  const latestDraftRef = useRef<SaveSecurityPolicyInput | null>(null);
  const persistedPolicyRef = useRef<SecurityPolicyDto | null>(policy);
  const onSavePolicyRef = useRef(onSavePolicy);

  useEffect(() => {
    onSavePolicyRef.current = onSavePolicy;
    persistedPolicyRef.current = policy;
  });

  useEffect(() => {
    mountedRef.current = true;
    return () => {
      mountedRef.current = false;
    };
  }, []);

  const policyReady = isDesktop && policy !== null;
  const defaultMode: ApprovalMode =
    optimisticPolicy?.defaultMode ?? policy?.defaultMode ?? DEFAULT_APPROVAL_MODE;
  const protectedPaths = optimisticPolicy?.protectedPaths ?? policy?.protectedPaths ?? [];
  const defaultProtectedPaths = policy?.defaultProtectedPaths ?? [];
  const workspaceTrustEntries = Object.entries(policy?.workspaceTrust ?? {});

  function snapshotPolicy(): SaveSecurityPolicyInput {
    const source = latestDraftRef.current ?? persistedPolicyRef.current;
    return {
      defaultMode: source?.defaultMode ?? DEFAULT_APPROVAL_MODE,
      protectedPaths: [...(source?.protectedPaths ?? [])],
    };
  }

  function enqueueAutoSave(nextInput: SaveSecurityPolicyInput) {
    if (!policyReady) return;
    latestDraftRef.current = nextInput;
    setOptimisticPolicy(nextInput);
    setSaveError(null);
    pendingNextRef.current = nextInput;

    if (flushingRef.current) return;

    flushingRef.current = true;
    void (async () => {
      try {
        while (pendingNextRef.current !== null) {
          const payload = pendingNextRef.current;
          pendingNextRef.current = null;
          try {
            await onSavePolicyRef.current(payload);
            if (!mountedRef.current) return;
            if (persistedPolicyRef.current) {
              persistedPolicyRef.current = { ...persistedPolicyRef.current, ...payload };
            }
            if (pendingNextRef.current === null) {
              latestDraftRef.current = null;
              setOptimisticPolicy(null);
              setSaveError(null);
            }
          } catch (error) {
            if (!mountedRef.current) return;
            if (pendingNextRef.current === null) {
              latestDraftRef.current = null;
              setOptimisticPolicy(null);
              setSaveError(normalizeIpcError(error));
            }
          }
        }
      } finally {
        flushingRef.current = false;
      }
    })();
  }

  function handleDefaultModeChange(nextMode: ApprovalMode) {
    const current = snapshotPolicy();
    enqueueAutoSave({ ...current, defaultMode: nextMode });
  }

  function handleAddProtectedPath(pattern: string) {
    const current = snapshotPolicy();
    if (current.protectedPaths.includes(pattern)) return;
    enqueueAutoSave({
      ...current,
      protectedPaths: [...current.protectedPaths, pattern],
    });
  }

  function handleRemoveProtectedPath(pattern: string) {
    const current = snapshotPolicy();
    enqueueAutoSave({
      ...current,
      protectedPaths: current.protectedPaths.filter((item) => item !== pattern),
    });
  }

  function handleResetProtectedPaths() {
    if (defaultProtectedPaths.length === 0) return;
    const current = snapshotPolicy();
    enqueueAutoSave({
      ...current,
      protectedPaths: [...defaultProtectedPaths],
    });
  }

  async function handleRevokeAllWorkspace(workspaceKey: string) {
    if (!policyReady || !onRevokeWorkspaceTrust || revokingKey !== null) return;
    setRevokingKey(workspaceKey);
    setSaveError(null);
    try {
      await onRevokeWorkspaceTrust({ workspaceKey, target: { kind: "all" } });
    } catch (error) {
      if (mountedRef.current) {
        setSaveError(normalizeIpcError(error));
      }
    } finally {
      if (mountedRef.current) {
        setRevokingKey(null);
      }
    }
  }

  const isSearching = tokenizeQuery(searchQuery).length > 0;
  const modeGroupHit = !isSearching || matchesQuery(searchQuery, SECURITY_MODE_KEYWORDS);
  const protectedPathsGroupHit =
    !isSearching ||
    matchesQuery(searchQuery, SECURITY_PROTECTED_PATHS_KEYWORDS) ||
    protectedPaths.some((pattern) => matchesQuery(searchQuery, pattern));
  const workspaceTrustGroupHit =
    !isSearching ||
    matchesQuery(searchQuery, SECURITY_WORKSPACE_TRUST_KEYWORDS) ||
    workspaceTrustEntries.some(([wsKey, entry]) =>
      matchesQuery(
        searchQuery,
        wsKey,
        ...entry.allowedTools,
        ...entry.extraDirs.map((dir) => dir.canonicalDir),
        ...entry.commandPrefixes.map((rule) => `${rule.shell} ${rule.prefix.join(" ")}`),
      ),
    );

  return (
    <div className="space-y-6">
      {modeGroupHit && (
        <SettingsGroup title="默认权限模式">
          {!isDesktop && (
            <div className="px-4 py-3 text-ui text-fg-secondary" role="status">
              桌面应用中可用
            </div>
          )}
          {isDesktop && policyLoading && policy === null && (
            <div className="px-4 py-3 text-ui text-fg-secondary" role="status">
              正在读取权限配置
            </div>
          )}
          <SettingsRow
            kind="action"
            label="新会话默认权限模式"
            control={() => (
              <SegmentedControl
                aria-label="新会话默认权限模式"
                value={defaultMode}
                options={APPROVAL_MODE_OPTIONS}
                disabled={!policyReady}
                onValueChange={handleDefaultModeChange}
              />
            )}
          />
        </SettingsGroup>
      )}

      {protectedPathsGroupHit && (
        <SecurityDeniedPathsGroup
          patterns={protectedPaths}
          defaultPatterns={defaultProtectedPaths}
          disabled={!policyReady}
          onAddPattern={handleAddProtectedPath}
          onRemovePattern={handleRemoveProtectedPath}
          onResetPatterns={handleResetProtectedPaths}
        />
      )}

      {workspaceTrustGroupHit && (
        <SettingsGroup title="工作区持久信任">
          {workspaceTrustEntries.length === 0 ? (
            <div className="px-4 py-3 text-ui text-fg-secondary">暂无工作区持久信任</div>
          ) : (
            workspaceTrustEntries.map(([workspaceKey, entry]) => (
              <div
                key={workspaceKey}
                data-settings-row
                className="flex min-h-11 items-center justify-between gap-4 px-4 py-2.5"
              >
                <div className="min-w-0 flex-1 space-y-0.5">
                  <div className="truncate font-mono text-ui text-fg">{workspaceKey}</div>
                  <div className="text-meta text-fg-secondary">
                    命令前缀 {entry.commandPrefixes.length} · 额外目录 {entry.extraDirs.length} ·
                    外部工具 {entry.allowedTools.length}
                  </div>
                </div>
                {onRevokeWorkspaceTrust && (
                  <Button
                    variant="plain"
                    size="sm"
                    disabled={!policyReady || revokingKey !== null}
                    onClick={() => void handleRevokeAllWorkspace(workspaceKey)}
                  >
                    清空
                  </Button>
                )}
              </div>
            ))
          )}
        </SettingsGroup>
      )}

      {isDesktop && policyError && policy === null && (
        <div role="alert" className="rounded-sm bg-danger-soft px-3 py-2 text-ui text-danger">
          无法读取安全策略：{policyError.message}
        </div>
      )}

      {saveError && (
        <div role="alert" className="rounded-sm bg-danger-soft px-3 py-2 text-ui text-danger">
          {saveError.message}
        </div>
      )}
    </div>
  );
}
