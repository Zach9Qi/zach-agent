import { useCallback, useEffect, useRef, useState } from "react";

import { normalizeIpcError } from "@/services/chat";
import type {
  ProviderProfileDto,
  TestProviderModelInput,
  TestProviderModelResult,
} from "@/types/ipc-provider";

import type { ModelProbeState } from "./model-probe-state";
import { makeModelProbeKey, type TestableModelEntry } from "./model-test-helpers";
import { buildTestModelPayloadFromProfile } from "./provider-profile-draft";

export const BATCH_PROBE_CONCURRENCY = 4;

interface UseModelProbesOptions {
  configReady: boolean;
  onTestModel?: (input: TestProviderModelInput) => Promise<TestProviderModelResult>;
}

function omitKeys(
  prev: Record<string, ModelProbeState>,
  keysToDrop: ReadonlySet<string>,
): Record<string, ModelProbeState> {
  if (keysToDrop.size === 0) return prev;
  let changed = false;
  const next: Record<string, ModelProbeState> = {};
  for (const [key, value] of Object.entries(prev)) {
    if (keysToDrop.has(key)) {
      changed = true;
    } else {
      next[key] = value;
    }
  }
  return changed ? next : prev;
}

// 管理模型广场的单模型与批量连通测试状态：
// 1) 按 profileId 维护单调递增纪元，保存/刷新/删除/清密钥后立刻失效旧状态并丢弃迟到响应；
// 2) 批量测试按有限并发池顺序推进，支持随时停止剩余队列并保留已完成结果。
export function useModelProbes({ configReady, onTestModel }: UseModelProbesOptions) {
  const [probeMap, setProbeMap] = useState<Record<string, ModelProbeState>>({});
  const [batchRunning, setBatchRunning] = useState(false);

  const mountedRef = useRef(true);
  const probeSeqRef = useRef<Map<string, number>>(new Map());
  const profileEpochRef = useRef<Map<string, number>>(new Map());
  const batchRunIdRef = useRef(0);
  const activeBatchTasksRef = useRef<Map<string, number>>(new Map());

  useEffect(() => {
    mountedRef.current = true;
    return () => {
      mountedRef.current = false;
    };
  }, []);

  const invalidateProfileProbes = useCallback((profileId: string) => {
    const nextEpoch = (profileEpochRef.current.get(profileId) ?? 0) + 1;
    profileEpochRef.current.set(profileId, nextEpoch);
    const prefix = `${profileId}::`;
    let removedBatchTask = false;
    for (const key of [...activeBatchTasksRef.current.keys()]) {
      if (key.startsWith(prefix)) {
        activeBatchTasksRef.current.delete(key);
        probeSeqRef.current.set(key, (probeSeqRef.current.get(key) ?? 0) + 1);
        removedBatchTask = true;
      }
    }
    if (removedBatchTask && activeBatchTasksRef.current.size === 0) {
      batchRunIdRef.current += 1;
      setBatchRunning(false);
    }
    setProbeMap((prev) => {
      let changed = false;
      const next: Record<string, ModelProbeState> = {};
      for (const [key, value] of Object.entries(prev)) {
        if (key.startsWith(prefix)) {
          changed = true;
        } else {
          next[key] = value;
        }
      }
      return changed ? next : prev;
    });
  }, []);

  const testSingleModel = useCallback(
    async (profile: ProviderProfileDto, modelId: string) => {
      if (!configReady || !onTestModel) return;
      const key = makeModelProbeKey(profile.id, modelId);
      const seq = (probeSeqRef.current.get(key) ?? 0) + 1;
      probeSeqRef.current.set(key, seq);
      activeBatchTasksRef.current.delete(key);
      const epoch = profileEpochRef.current.get(profile.id) ?? 0;

      setProbeMap((prev) => ({ ...prev, [key]: { status: "testing" } }));
      try {
        const result = await onTestModel(buildTestModelPayloadFromProfile(profile, modelId));
        if (
          !mountedRef.current ||
          probeSeqRef.current.get(key) !== seq ||
          (profileEpochRef.current.get(profile.id) ?? 0) !== epoch
        ) {
          return;
        }
        setProbeMap((prev) => ({
          ...prev,
          [key]: { status: "ok", latencyMs: result.latencyMs },
        }));
      } catch (error) {
        if (
          !mountedRef.current ||
          probeSeqRef.current.get(key) !== seq ||
          (profileEpochRef.current.get(profile.id) ?? 0) !== epoch
        ) {
          return;
        }
        setProbeMap((prev) => ({
          ...prev,
          [key]: { status: "error", message: normalizeIpcError(error).message },
        }));
      }
    },
    [configReady, onTestModel],
  );

  const testBatchModels = useCallback(
    async (targets: readonly TestableModelEntry[]) => {
      if (!configReady || !onTestModel || targets.length === 0) return;

      const uniqueTargets: TestableModelEntry[] = [];
      const seen = new Set<string>();
      for (const target of targets) {
        if (seen.has(target.key)) continue;
        seen.add(target.key);
        uniqueTargets.push(target);
      }
      if (uniqueTargets.length === 0) return;

      const batchId = batchRunIdRef.current + 1;
      batchRunIdRef.current = batchId;

      const tasks = uniqueTargets.map((entry) => {
        const seq = (probeSeqRef.current.get(entry.key) ?? 0) + 1;
        probeSeqRef.current.set(entry.key, seq);
        const epoch = profileEpochRef.current.get(entry.profile.id) ?? 0;
        return { entry, seq, epoch };
      });

      const previousPending = new Set<string>();
      for (const [prevKey] of activeBatchTasksRef.current) {
        if (!seen.has(prevKey)) {
          previousPending.add(prevKey);
          probeSeqRef.current.set(prevKey, (probeSeqRef.current.get(prevKey) ?? 0) + 1);
        }
      }
      activeBatchTasksRef.current.clear();
      for (const task of tasks) {
        activeBatchTasksRef.current.set(task.entry.key, task.seq);
      }

      setBatchRunning(true);
      setProbeMap((prev) => {
        const cleaned = omitKeys(prev, previousPending);
        const next: Record<string, ModelProbeState> = { ...cleaned };
        for (const task of tasks) {
          next[task.entry.key] = { status: "queued" };
        }
        return next;
      });

      let cursor = 0;
      const workerCount = Math.min(BATCH_PROBE_CONCURRENCY, tasks.length);

      const finishBatchTask = (key: string, seq: number) => {
        if (activeBatchTasksRef.current.get(key) === seq) {
          activeBatchTasksRef.current.delete(key);
        }
        // 多服务商并发批量中若某失效服务商请求仍在挂起，其余有效任务全部收口后即刻释放 batchRunning，避免界面长期卡在“停止测试”。
        if (
          mountedRef.current &&
          batchRunIdRef.current === batchId &&
          activeBatchTasksRef.current.size === 0
        ) {
          batchRunIdRef.current += 1;
          setBatchRunning(false);
        }
      };

      const runWorker = async () => {
        while (mountedRef.current && batchRunIdRef.current === batchId) {
          const task = tasks[cursor];
          cursor += 1;
          if (!task) break;
          const { entry, seq, epoch } = task;
          if (
            probeSeqRef.current.get(entry.key) !== seq ||
            (profileEpochRef.current.get(entry.profile.id) ?? 0) !== epoch
          ) {
            finishBatchTask(entry.key, seq);
            continue;
          }

          setProbeMap((prev) => ({ ...prev, [entry.key]: { status: "testing" } }));
          try {
            const result = await onTestModel(
              buildTestModelPayloadFromProfile(entry.profile, entry.model),
            );
            finishBatchTask(entry.key, seq);
            if (
              !mountedRef.current ||
              probeSeqRef.current.get(entry.key) !== seq ||
              (profileEpochRef.current.get(entry.profile.id) ?? 0) !== epoch
            ) {
              continue;
            }
            setProbeMap((prev) => ({
              ...prev,
              [entry.key]: { status: "ok", latencyMs: result.latencyMs },
            }));
          } catch (error) {
            finishBatchTask(entry.key, seq);
            if (
              !mountedRef.current ||
              probeSeqRef.current.get(entry.key) !== seq ||
              (profileEpochRef.current.get(entry.profile.id) ?? 0) !== epoch
            ) {
              continue;
            }
            setProbeMap((prev) => ({
              ...prev,
              [entry.key]: { status: "error", message: normalizeIpcError(error).message },
            }));
          }
        }
      };

      try {
        await Promise.all(Array.from({ length: workerCount }, () => runWorker()));
      } finally {
        if (mountedRef.current && batchRunIdRef.current === batchId) {
          activeBatchTasksRef.current.clear();
          setBatchRunning(false);
        }
      }
    },
    [configReady, onTestModel],
  );

  const stopBatchTest = useCallback(() => {
    batchRunIdRef.current += 1;
    const pendingKeys = new Set(activeBatchTasksRef.current.keys());
    activeBatchTasksRef.current.clear();
    for (const key of pendingKeys) {
      probeSeqRef.current.set(key, (probeSeqRef.current.get(key) ?? 0) + 1);
    }
    setBatchRunning(false);
    setProbeMap((prev) => omitKeys(prev, pendingKeys));
  }, []);

  const clearProbeResults = useCallback(() => {
    batchRunIdRef.current += 1;
    activeBatchTasksRef.current.clear();
    for (const key of [...probeSeqRef.current.keys()]) {
      probeSeqRef.current.set(key, (probeSeqRef.current.get(key) ?? 0) + 1);
    }
    setBatchRunning(false);
    setProbeMap({});
  }, []);

  return {
    probeMap,
    batchRunning,
    invalidateProfileProbes,
    testSingleModel,
    testBatchModels,
    stopBatchTest,
    clearProbeResults,
  };
}
