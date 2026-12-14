import { useCallback, useEffect, useRef, useState } from "react";

import { normalizeIpcError } from "@/services/ipc-error";
import {
  deletePromptAsset,
  getPromptAssetsSnapshot,
  openPromptAssetsDir,
  savePromptAsset,
  updatePromptSettings,
} from "@/services/prompts";
import type { IpcError } from "@/types/ipc-common";
import type {
  PromptAssetDeleteInput,
  PromptAssetDirKind,
  PromptAssetSaveInput,
  PromptAssetsSnapshotDto,
  UpdatePromptSettingsInput,
} from "@/types/ipc-prompts";

export type PromptAssetMutationDomain = "settings" | "profile" | "preset" | "rule";

export interface PromptAssetMutationErrors {
  settings: IpcError | null;
  profile: IpcError | null;
  preset: IpcError | null;
  rule: IpcError | null;
  dir: IpcError | null;
}

const EMPTY_MUTATION_ERRORS: PromptAssetMutationErrors = {
  settings: null,
  profile: null,
  preset: null,
  rule: null,
  dir: null,
};

export interface UsePromptAssetsOptions {
  enabled: boolean;
  workspaceRoot?: string | null;
  // 传入工作区信任签名，切换受信任状态时自动重拉 WORKSPACE_RULES
  workspaceTrustKey?: string;
  onPresetsMutated?: (() => void) | undefined;
}

export interface PromptAssetsController {
  snapshot: PromptAssetsSnapshotDto | null;
  loading: boolean;
  loadError: IpcError | null;
  pending: boolean;
  errors: PromptAssetMutationErrors;
  clearError: (domain: keyof PromptAssetMutationErrors) => void;
  refresh: () => Promise<void>;
  updateSettings: (input: UpdatePromptSettingsInput) => Promise<boolean>;
  saveAsset: (input: PromptAssetSaveInput) => Promise<boolean>;
  deleteAsset: (input: PromptAssetDeleteInput) => Promise<boolean>;
  openDir: (kind: PromptAssetDirKind) => Promise<void>;
  // 供 T-162 挂载 SkillsView / TemplatesView 导入后统一刷新快照与预设列表
  notifyAssetsChanged: () => Promise<void>;
}

function normalizeWorkspaceRoot(value?: string | null): string | null {
  const trimmed = value?.trim();
  return trimmed ? trimmed : null;
}

function applyOptimisticSettings(
  prev: PromptAssetsSnapshotDto,
  input: UpdatePromptSettingsInput,
): PromptAssetsSnapshotDto {
  const presetId = input.defaultPresetId?.trim();
  return {
    ...prev,
    settings: {
      ...(presetId ? { defaultPresetId: presetId } : {}),
      externalInstructionsEnabled: input.externalInstructionsEnabled,
    },
  };
}

function upsertById<T extends { id: string; scope: string }>(
  items: readonly T[],
  nextItem: T,
): T[] {
  const index = items.findIndex((item) => item.id === nextItem.id && item.scope === nextItem.scope);
  if (index === -1) {
    return [...items, nextItem];
  }
  const next = [...items];
  next[index] = nextItem;
  return next;
}

function applyOptimisticSave(
  prev: PromptAssetsSnapshotDto,
  input: PromptAssetSaveInput,
): PromptAssetsSnapshotDto {
  if (input.kind === "profile") {
    return {
      ...prev,
      profile: {
        enabled: input.enabled,
        body: input.body,
        sourcePath: prev.profile?.sourcePath ?? "profile.md",
      },
    };
  }
  if (input.kind === "preset") {
    const existing = prev.presets.find((item) => item.id === input.id && item.scope === "global");
    const nextPreset = {
      id: input.id,
      name: input.name,
      description: input.description,
      scope: "global" as const,
      readonly: false,
      enabled: input.enabled,
      body: input.body,
      ...(existing?.sourcePath ? { sourcePath: existing.sourcePath } : {}),
      ...(input.defaultModel ? { defaultModel: input.defaultModel } : {}),
      ...(input.defaultReasoningEffort
        ? { defaultReasoningEffort: input.defaultReasoningEffort }
        : {}),
      ...(input.defaultApprovalMode ? { defaultApprovalMode: input.defaultApprovalMode } : {}),
      ...(input.allowedTools && input.allowedTools.length > 0
        ? { allowedTools: [...input.allowedTools] }
        : {}),
      ...(input.allowedSkills && input.allowedSkills.length > 0
        ? { allowedSkills: [...input.allowedSkills] }
        : {}),
    };
    const clearDefault = !input.enabled && prev.settings.defaultPresetId === input.id;
    return {
      ...prev,
      settings: clearDefault
        ? { externalInstructionsEnabled: prev.settings.externalInstructionsEnabled }
        : prev.settings,
      presets: upsertById(prev.presets, nextPreset),
    };
  }
  if (input.kind === "rule") {
    const existing = prev.rules.find((item) => item.id === input.id && item.scope === "global");
    const nextRule = {
      id: input.id,
      title: input.title,
      description: input.description,
      enabled: input.enabled,
      scope: "global" as const,
      readonly: false,
      sourcePath: existing?.sourcePath ?? `rules/${input.id}.md`,
      paths: [...input.paths],
      body: input.body,
    };
    return {
      ...prev,
      rules: upsertById(prev.rules, nextRule),
    };
  }
  return prev;
}

function applyOptimisticDelete(
  prev: PromptAssetsSnapshotDto,
  input: PromptAssetDeleteInput,
): PromptAssetsSnapshotDto {
  if (input.kind === "profile") {
    const next = { ...prev };
    delete next.profile;
    return next;
  }
  const scopeFilter = input.scope ?? null;
  const matchesTarget = (item: { id: string; scope: string; readonly: boolean }) =>
    item.id === input.id &&
    (scopeFilter ? item.scope === scopeFilter : item.scope === "global") &&
    !item.readonly;
  if (input.kind === "preset") {
    const clearDefault = prev.settings.defaultPresetId === input.id;
    return {
      ...prev,
      settings: clearDefault
        ? { externalInstructionsEnabled: prev.settings.externalInstructionsEnabled }
        : prev.settings,
      presets: prev.presets.filter((item) => !matchesTarget(item)),
    };
  }
  if (input.kind === "rule") {
    return {
      ...prev,
      rules: prev.rules.filter((item) => !matchesTarget(item)),
    };
  }
  return prev;
}

function mergeWorkspaceContextIfOmitted(
  serverSnap: PromptAssetsSnapshotDto,
  previousSnap: PromptAssetsSnapshotDto | null,
  expectedWorkspaceRoot: string | null,
): { merged: PromptAssetsSnapshotDto; needsWorkspaceRefresh: boolean } {
  if (!expectedWorkspaceRoot || serverSnap.workspaceRoot === expectedWorkspaceRoot) {
    return { merged: serverSnap, needsWorkspaceRefresh: false };
  }
  if (!previousSnap || previousSnap.workspaceRoot !== expectedWorkspaceRoot) {
    return { merged: serverSnap, needsWorkspaceRefresh: true };
  }
  // 后端 save/delete 当前返回全局快照（workspaceRoot 为空），先保留已有工作区只读规则避免闪烁，再异步补全最新快照。
  return {
    merged: {
      ...serverSnap,
      workspaceRoot: previousSnap.workspaceRoot,
      workspaceTrusted: previousSnap.workspaceTrusted,
      rules: [
        ...serverSnap.rules.filter((r) => r.scope !== "workspace"),
        ...previousSnap.rules.filter((r) => r.scope === "workspace"),
      ],
      skills: [
        ...serverSnap.skills.filter((s) => s.scope !== "workspace"),
        ...previousSnap.skills.filter((s) => s.scope === "workspace"),
      ],
      templates: [
        ...serverSnap.templates.filter((t) => t.scope !== "workspace"),
        ...previousSnap.templates.filter((t) => t.scope === "workspace"),
      ],
    },
    needsWorkspaceRefresh: true,
  };
}

function resolveSaveDomain(input: PromptAssetSaveInput): PromptAssetMutationDomain {
  if (input.kind === "profile") return "profile";
  if (input.kind === "preset") return "preset";
  return "rule";
}

function resolveDeleteDomain(input: PromptAssetDeleteInput): PromptAssetMutationDomain {
  if (input.kind === "profile") return "profile";
  if (input.kind === "preset") return "preset";
  return "rule";
}

/** 管理设置页「指令与技能」资产快照读取、并发防竞态与序列化乐观写回。 */
export function usePromptAssets(options: UsePromptAssetsOptions): PromptAssetsController {
  const { enabled, workspaceTrustKey, onPresetsMutated } = options;
  const normalizedWorkspaceRoot = normalizeWorkspaceRoot(options.workspaceRoot);
  const fetchKey = enabled
    ? `${normalizedWorkspaceRoot ?? ""}::${workspaceTrustKey ?? ""}`
    : null;

  const [snapshot, setSnapshotState] = useState<PromptAssetsSnapshotDto | null>(null);
  const [manualRefreshing, setManualRefreshing] = useState(false);
  const [settledKey, setSettledKey] = useState<string | null>(null);
  const [loadError, setLoadError] = useState<IpcError | null>(null);
  const [pendingCount, setPendingCount] = useState(0);
  const [errors, setErrors] = useState<PromptAssetMutationErrors>(EMPTY_MUTATION_ERRORS);

  const snapshotRef = useRef<PromptAssetsSnapshotDto | null>(null);
  const committedSnapshotRef = useRef<PromptAssetsSnapshotDto | null>(null);
  const requestSeqRef = useRef(0);
  const writeQueueRef = useRef<Promise<void>>(Promise.resolve());
  const workspaceRootRef = useRef<string | null>(normalizedWorkspaceRoot);
  const onPresetsMutatedRef = useRef(onPresetsMutated);

  useEffect(() => {
    workspaceRootRef.current = normalizedWorkspaceRoot;
    onPresetsMutatedRef.current = onPresetsMutated;
  }, [normalizedWorkspaceRoot, onPresetsMutated]);

  const setDisplayedSnapshot = useCallback((next: PromptAssetsSnapshotDto | null) => {
    snapshotRef.current = next;
    setSnapshotState(next);
  }, []);

  const commitSnapshot = useCallback(
    (next: PromptAssetsSnapshotDto, updateDisplayed: boolean) => {
      committedSnapshotRef.current = next;
      if (updateDisplayed) {
        setDisplayedSnapshot(next);
      }
    },
    [setDisplayedSnapshot],
  );

  const clearError = useCallback((domain: keyof PromptAssetMutationErrors) => {
    setErrors((prev) => (prev[domain] === null ? prev : { ...prev, [domain]: null }));
  }, []);

  const setDomainError = useCallback(
    (domain: keyof PromptAssetMutationErrors, error: IpcError | null) => {
      setErrors((prev) => ({ ...prev, [domain]: error }));
    },
    [],
  );

  const refresh = useCallback(async () => {
    const seq = ++requestSeqRef.current;
    const requestedRoot = workspaceRootRef.current;
    setManualRefreshing(true);
    setLoadError(null);
    try {
      const next = await getPromptAssetsSnapshot({ workspaceRoot: requestedRoot });
      if (seq !== requestSeqRef.current) return;
      commitSnapshot(next, true);
    } catch (error) {
      if (seq !== requestSeqRef.current) return;
      setLoadError(normalizeIpcError(error));
    } finally {
      if (seq === requestSeqRef.current) {
        setManualRefreshing(false);
      }
    }
  }, [commitSnapshot]);

  useEffect(() => {
    if (!enabled || !fetchKey) return;
    let active = true;
    const seq = ++requestSeqRef.current;
    getPromptAssetsSnapshot({ workspaceRoot: normalizedWorkspaceRoot }).then(
      (next) => {
        if (!active || seq !== requestSeqRef.current) return;
        commitSnapshot(next, true);
        setLoadError(null);
        setSettledKey(fetchKey);
      },
      (error: unknown) => {
        if (!active || seq !== requestSeqRef.current) return;
        setLoadError(normalizeIpcError(error));
        setSettledKey(fetchKey);
      },
    );
    return () => {
      active = false;
    };
  }, [enabled, normalizedWorkspaceRoot, fetchKey, commitSnapshot]);

  const loading = manualRefreshing || (enabled && settledKey !== fetchKey);

  const enqueueMutation = useCallback(
    <T>(
      domain: PromptAssetMutationDomain,
      applyOptimistic: (current: PromptAssetsSnapshotDto) => PromptAssetsSnapshotDto,
      execute: (writeEpoch: number) => Promise<T>,
      onSuccess: (result: T, writeEpoch: number) => Promise<void> | void,
    ): Promise<boolean> => {
      const writeEpoch = ++requestSeqRef.current;
      setPendingCount((count) => count + 1);
      setDomainError(domain, null);

      if (snapshotRef.current) {
        setDisplayedSnapshot(applyOptimistic(snapshotRef.current));
      }

      const task = writeQueueRef.current.then(async () => {
        try {
          const result = await execute(writeEpoch);
          await onSuccess(result, writeEpoch);
          return true;
        } catch (error) {
          if (writeEpoch === requestSeqRef.current && committedSnapshotRef.current) {
            setDisplayedSnapshot(committedSnapshotRef.current);
          }
          setDomainError(domain, normalizeIpcError(error));
          return false;
        } finally {
          setPendingCount((count) => Math.max(0, count - 1));
        }
      });

      writeQueueRef.current = task.then(
        () => undefined,
        () => undefined,
      );
      return task;
    },
    [setDisplayedSnapshot, setDomainError],
  );

  const updateSettings = useCallback(
    (input: UpdatePromptSettingsInput): Promise<boolean> => {
      const previousExternalEnabled =
        committedSnapshotRef.current?.settings.externalInstructionsEnabled;
      return enqueueMutation(
        "settings",
        (prev) => applyOptimisticSettings(prev, input),
        () => updatePromptSettings(input),
        async (nextSettings, writeEpoch) => {
          const base = committedSnapshotRef.current;
          if (base) {
            const nextSnap: PromptAssetsSnapshotDto = {
              ...base,
              settings: nextSettings,
            };
            commitSnapshot(nextSnap, writeEpoch === requestSeqRef.current);
          }
          onPresetsMutatedRef.current?.();
          const currentRoot = workspaceRootRef.current;
          if (
            currentRoot &&
            previousExternalEnabled !== undefined &&
            previousExternalEnabled !== nextSettings.externalInstructionsEnabled
          ) {
            try {
              const refreshed = await getPromptAssetsSnapshot({ workspaceRoot: currentRoot });
              if (writeEpoch === requestSeqRef.current) {
                commitSnapshot(refreshed, true);
              }
            } catch {
              // settings 已确认持久化，软刷新工作区指令失败时不回滚设置
            }
          }
        },
      );
    },
    [commitSnapshot, enqueueMutation],
  );

  const saveAsset = useCallback(
    (input: PromptAssetSaveInput): Promise<boolean> => {
      const domain = resolveSaveDomain(input);
      return enqueueMutation(
        domain,
        (prev) => applyOptimisticSave(prev, input),
        () => savePromptAsset(input),
        async (serverSnap, writeEpoch) => {
          const currentRoot = workspaceRootRef.current;
          const { merged, needsWorkspaceRefresh } = mergeWorkspaceContextIfOmitted(
            serverSnap,
            committedSnapshotRef.current,
            currentRoot,
          );
          commitSnapshot(merged, writeEpoch === requestSeqRef.current);
          if (input.kind === "preset") {
            onPresetsMutatedRef.current?.();
          }
          if (needsWorkspaceRefresh && currentRoot) {
            try {
              const refreshed = await getPromptAssetsSnapshot({ workspaceRoot: currentRoot });
              if (writeEpoch === requestSeqRef.current) {
                commitSnapshot(refreshed, true);
              }
            } catch {
              // 保留已合并的工作区规则与保存后的全局资产状态
            }
          }
        },
      );
    },
    [commitSnapshot, enqueueMutation],
  );

  const deleteAsset = useCallback(
    (input: PromptAssetDeleteInput): Promise<boolean> => {
      const domain = resolveDeleteDomain(input);
      return enqueueMutation(
        domain,
        (prev) => applyOptimisticDelete(prev, input),
        () => deletePromptAsset(input),
        async (serverSnap, writeEpoch) => {
          const currentRoot = workspaceRootRef.current;
          const { merged, needsWorkspaceRefresh } = mergeWorkspaceContextIfOmitted(
            serverSnap,
            committedSnapshotRef.current,
            currentRoot,
          );
          commitSnapshot(merged, writeEpoch === requestSeqRef.current);
          if (input.kind === "preset") {
            onPresetsMutatedRef.current?.();
          }
          if (needsWorkspaceRefresh && currentRoot) {
            try {
              const refreshed = await getPromptAssetsSnapshot({ workspaceRoot: currentRoot });
              if (writeEpoch === requestSeqRef.current) {
                commitSnapshot(refreshed, true);
              }
            } catch {
              // 保留已合并的快照状态
            }
          }
        },
      );
    },
    [commitSnapshot, enqueueMutation],
  );

  const openDir = useCallback(
    async (kind: PromptAssetDirKind) => {
      setDomainError("dir", null);
      try {
        await openPromptAssetsDir({ kind });
      } catch (error) {
        setDomainError("dir", normalizeIpcError(error));
      }
    },
    [setDomainError],
  );

  const notifyAssetsChanged = useCallback(async () => {
    await refresh();
    onPresetsMutatedRef.current?.();
  }, [refresh]);

  return {
    snapshot,
    loading,
    loadError,
    pending: pendingCount > 0,
    errors,
    clearError,
    refresh,
    updateSettings,
    saveAsset,
    deleteAsset,
    openDir,
    notifyAssetsChanged,
  };
}
