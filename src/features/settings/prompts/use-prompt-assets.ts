import { useCallback, useEffect, useRef, useState } from "react";

import { normalizeIpcError } from "@/services/ipc-error";
import {
  deletePromptAsset,
  getPromptAssetsSnapshot,
  importSkillDirectory,
  openPromptAssetsDir,
  savePromptAsset,
  updatePromptSettings,
} from "@/services/prompts";
import type { IpcError } from "@/types/ipc-common";
import type {
  ImportSkillDirectoryInput,
  ImportSkillDirectoryResultDto,
  PromptAssetDeleteInput,
  PromptAssetDirKind,
  PromptAssetSaveInput,
  PromptAssetsSnapshotDto,
  UpdatePromptSettingsInput,
} from "@/types/ipc-prompts";

import {
  applyOptimisticDelete,
  applyOptimisticSave,
  applyOptimisticSettings,
  mergeWorkspaceContextIfOmitted,
  normalizeWorkspaceRoot,
  resolveAssetDomain,
  upsertById,
} from "./prompt-asset-optimistic";

export type PromptAssetMutationDomain =
  | "settings"
  | "profile"
  | "preset"
  | "rule"
  | "skill"
  | "template";

export interface PromptAssetMutationErrors {
  settings: IpcError | null;
  profile: IpcError | null;
  preset: IpcError | null;
  rule: IpcError | null;
  skill: IpcError | null;
  template: IpcError | null;
  dir: IpcError | null;
}

const EMPTY_MUTATION_ERRORS: PromptAssetMutationErrors = {
  settings: null,
  profile: null,
  preset: null,
  rule: null,
  skill: null,
  template: null,
  dir: null,
};

export type ImportSkillOutcome =
  | { ok: true; result: ImportSkillDirectoryResultDto }
  | { ok: false; conflict: boolean; error: IpcError };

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
  importSkill: (input: ImportSkillDirectoryInput) => Promise<ImportSkillOutcome>;
  openDir: (kind: PromptAssetDirKind) => Promise<void>;
  // 供 SkillsView / TemplatesView 导入后统一刷新快照与预设列表
  notifyAssetsChanged: () => Promise<void>;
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

  const commitMutatedAssetSnapshot = useCallback(
    async (
      kind: PromptAssetSaveInput["kind"] | PromptAssetDeleteInput["kind"],
      serverSnap: PromptAssetsSnapshotDto,
      writeEpoch: number,
    ) => {
      const currentRoot = workspaceRootRef.current;
      const { merged, needsWorkspaceRefresh } = mergeWorkspaceContextIfOmitted(
        serverSnap,
        committedSnapshotRef.current,
        currentRoot,
      );
      commitSnapshot(merged, writeEpoch === writeSeqRef.current);
      if (kind === "preset") {
        onPresetsMutatedRef.current?.();
      }
      if (needsWorkspaceRefresh) {
        await refreshWorkspaceAfterMutation(currentRoot, writeEpoch, loadSeqRef.current);
      }
    },
    [commitSnapshot, refreshWorkspaceAfterMutation],
  );

  const saveAsset = useCallback(
    (input: PromptAssetSaveInput): Promise<boolean> =>
      enqueueMutation(
        resolveAssetDomain(input.kind),
        (prev) => applyOptimisticSave(prev, input),
        () => savePromptAsset(input),
        (serverSnap, writeEpoch) => commitMutatedAssetSnapshot(input.kind, serverSnap, writeEpoch),
      ),
    [commitMutatedAssetSnapshot, enqueueMutation],
  );

  const deleteAsset = useCallback(
    (input: PromptAssetDeleteInput): Promise<boolean> =>
      enqueueMutation(
        resolveAssetDomain(input.kind),
        (prev) => applyOptimisticDelete(prev, input),
        () => deletePromptAsset(input),
        (serverSnap, writeEpoch) => commitMutatedAssetSnapshot(input.kind, serverSnap, writeEpoch),
      ),
    [commitMutatedAssetSnapshot, enqueueMutation],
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

  const importSkill = useCallback(
    (input: ImportSkillDirectoryInput): Promise<ImportSkillOutcome> => {
      const writeEpoch = ++writeSeqRef.current;
      pendingWritesRef.current += 1;
      setPendingCount((count) => count + 1);
      setDomainError("skill", null);

      const task = writeQueueRef.current.then(async (): Promise<ImportSkillOutcome> => {
        try {
          const result = await importSkillDirectory(input);
          const currentRoot = workspaceRootRef.current;
          const baseSnap = committedSnapshotRef.current;
          const fallbackSnap = baseSnap
            ? { ...baseSnap, skills: upsertById(baseSnap.skills, result.skill) }
            : null;
          let resolvedSnap = fallbackSnap;
          try {
            resolvedSnap = await getPromptAssetsSnapshot({ workspaceRoot: currentRoot });
          } catch {
            // 保留已导入技能的乐观合并结果，不因附带重拉失败阻断成功反馈
          }
          if (
            mountedRef.current &&
            resolvedSnap &&
            workspaceRootRef.current === currentRoot
          ) {
            commitSnapshot(resolvedSnap, writeEpoch === writeSeqRef.current);
          }
          onPresetsMutatedRef.current?.();
          return { ok: true, result };
        } catch (error) {
          if (
            mountedRef.current &&
            writeEpoch === writeSeqRef.current &&
            committedSnapshotRef.current
          ) {
            setDisplayedSnapshot(committedSnapshotRef.current);
          }
          const normalized = normalizeIpcError(error);
          const conflict = normalized.code === "CONFLICT" && !input.overwrite;
          if (mountedRef.current && !conflict) {
            setDomainError("skill", normalized);
          }
          return { ok: false, conflict, error: normalized };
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
    [commitSnapshot, setDisplayedSnapshot, setDomainError],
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
    importSkill,
    openDir,
    notifyAssetsChanged,
  };
}
