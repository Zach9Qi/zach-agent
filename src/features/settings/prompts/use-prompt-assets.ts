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
  const loadSeqRef = useRef(0);
  const refreshTokenRef = useRef(0);
  const writeSeqRef = useRef(0);
  const completedWriteSeqRef = useRef(0);
  const pendingWritesRef = useRef(0);
  const writeQueueRef = useRef<Promise<void>>(Promise.resolve());
  const workspaceRootRef = useRef<string | null>(normalizedWorkspaceRoot);
  const onPresetsMutatedRef = useRef(onPresetsMutated);
  const mountedRef = useRef(true);

  useEffect(() => {
    mountedRef.current = true;
    return () => {
      mountedRef.current = false;
    };
  }, []);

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

  const fetchLatestSettledSnapshot = useCallback(
    async (
      loadSeq: number,
      getTargetRoot: () => string | null,
      isStillActive: () => boolean,
    ): Promise<PromptAssetsSnapshotDto | null> => {
      while (isStillActive() && loadSeq === loadSeqRef.current) {
        if (pendingWritesRef.current > 0) {
          await writeQueueRef.current;
          continue;
        }
        const startWriteSeq = writeSeqRef.current;
        const startCompletedWriteSeq = completedWriteSeqRef.current;
        const next = await getPromptAssetsSnapshot({ workspaceRoot: getTargetRoot() });
        if (!isStillActive() || loadSeq !== loadSeqRef.current) {
          return null;
        }
        // 读盘期间若有写入入队或完成，该快照可能读到写前旧盘，待写队列排空后再重拉以免覆盖新写入。
        if (
          pendingWritesRef.current > 0 ||
          writeSeqRef.current !== startWriteSeq ||
          completedWriteSeqRef.current !== startCompletedWriteSeq
        ) {
          await writeQueueRef.current;
          continue;
        }
        return next;
      }
      return null;
    },
    [],
  );

  const refresh = useCallback(async () => {
    const loadSeq = ++loadSeqRef.current;
    const refreshToken = ++refreshTokenRef.current;
    const requestedRoot = workspaceRootRef.current;
    setManualRefreshing(true);
    setLoadError(null);
    try {
      const next = await fetchLatestSettledSnapshot(
        loadSeq,
        () => requestedRoot,
        () => mountedRef.current,
      );
      if (!mountedRef.current || loadSeq !== loadSeqRef.current || !next) return;
      commitSnapshot(next, true);
    } catch (error) {
      if (!mountedRef.current || loadSeq !== loadSeqRef.current) return;
      setLoadError(normalizeIpcError(error));
    } finally {
      if (mountedRef.current && refreshToken === refreshTokenRef.current) {
        setManualRefreshing(false);
      }
    }
  }, [commitSnapshot, fetchLatestSettledSnapshot]);

  useEffect(() => {
    if (!enabled || !fetchKey) return;
    let active = true;
    const loadSeq = ++loadSeqRef.current;
    fetchLatestSettledSnapshot(
      loadSeq,
      () => normalizedWorkspaceRoot,
      () => active,
    ).then(
      (next) => {
        if (!active || loadSeq !== loadSeqRef.current || !next) return;
        commitSnapshot(next, true);
        setLoadError(null);
        setSettledKey(fetchKey);
      },
      (error: unknown) => {
        if (!active || loadSeq !== loadSeqRef.current) return;
        setLoadError(normalizeIpcError(error));
        setSettledKey(fetchKey);
      },
    );
    return () => {
      active = false;
    };
  }, [enabled, normalizedWorkspaceRoot, fetchKey, commitSnapshot, fetchLatestSettledSnapshot]);

  const loading = manualRefreshing || (enabled && settledKey !== fetchKey);

  const refreshWorkspaceAfterMutation = useCallback(
    async (currentRoot: string | null, writeEpoch: number, expectedLoadSeq: number) => {
      if (!currentRoot) return;
      try {
        const refreshed = await getPromptAssetsSnapshot({ workspaceRoot: currentRoot });
        if (
          mountedRef.current &&
          writeEpoch === writeSeqRef.current &&
          expectedLoadSeq === loadSeqRef.current &&
          workspaceRootRef.current === currentRoot
        ) {
          commitSnapshot(refreshed, true);
        }
      } catch {
        // 保留已合并的持久化快照，不回滚已提交的写操作
      }
    },
    [commitSnapshot],
  );

  const enqueueMutation = useCallback(
    <T>(
      domain: PromptAssetMutationDomain,
      applyOptimistic: (current: PromptAssetsSnapshotDto) => PromptAssetsSnapshotDto,
      execute: (writeEpoch: number) => Promise<T>,
      onSuccess: (result: T, writeEpoch: number) => Promise<void> | void,
    ): Promise<boolean> => {
      const writeEpoch = ++writeSeqRef.current;
      pendingWritesRef.current += 1;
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
          if (
            mountedRef.current &&
            writeEpoch === writeSeqRef.current &&
            committedSnapshotRef.current
          ) {
            setDisplayedSnapshot(committedSnapshotRef.current);
          }
          if (mountedRef.current) {
            setDomainError(domain, normalizeIpcError(error));
          }
          return false;
        } finally {
          pendingWritesRef.current = Math.max(0, pendingWritesRef.current - 1);
          completedWriteSeqRef.current += 1;
          if (mountedRef.current) {
            setPendingCount((count) => Math.max(0, count - 1));
          }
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
      return enqueueMutation(
        "settings",
        (prev) => applyOptimisticSettings(prev, input),
        () => updatePromptSettings(input),
        async (nextSettings, writeEpoch) => {
          const base = committedSnapshotRef.current;
          const previousExternalEnabled = base?.settings.externalInstructionsEnabled;
          if (base) {
            const nextSnap: PromptAssetsSnapshotDto = {
              ...base,
              settings: nextSettings,
            };
            commitSnapshot(nextSnap, writeEpoch === writeSeqRef.current);
          }
          onPresetsMutatedRef.current?.();
          const currentRoot = workspaceRootRef.current;
          if (
            currentRoot &&
            previousExternalEnabled !== undefined &&
            previousExternalEnabled !== nextSettings.externalInstructionsEnabled
          ) {
            await refreshWorkspaceAfterMutation(currentRoot, writeEpoch, loadSeqRef.current);
          }
        },
      );
    },
    [commitSnapshot, enqueueMutation, refreshWorkspaceAfterMutation],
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
          commitSnapshot(merged, writeEpoch === writeSeqRef.current);
          if (input.kind === "preset") {
            onPresetsMutatedRef.current?.();
          }
          if (needsWorkspaceRefresh) {
            await refreshWorkspaceAfterMutation(currentRoot, writeEpoch, loadSeqRef.current);
          }
        },
      );
    },
    [commitSnapshot, enqueueMutation, refreshWorkspaceAfterMutation],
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
          commitSnapshot(merged, writeEpoch === writeSeqRef.current);
          if (input.kind === "preset") {
            onPresetsMutatedRef.current?.();
          }
          if (needsWorkspaceRefresh) {
            await refreshWorkspaceAfterMutation(currentRoot, writeEpoch, loadSeqRef.current);
          }
        },
      );
    },
    [commitSnapshot, enqueueMutation, refreshWorkspaceAfterMutation],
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
