import { useEffect, useRef, useState } from "react";

import { normalizeIpcError } from "@/services/chat";
import type { TestProviderModelInput, TestProviderModelResult } from "@/types/ipc-provider";

import type { ModelProbeState } from "./model-probe-state";
import { buildTestModelPayloadFromDraft, type ProfileDraft } from "./provider-profile-draft";

interface UseProfileDraftProbesOptions {
  draft: ProfileDraft;
  configReady: boolean;
  editorBusy: boolean;
  effectiveKeyConfigured: boolean;
  onTestModel?: (input: TestProviderModelInput) => Promise<TestProviderModelResult>;
}

/**
 * 编排服务商草稿弹窗内的单模型连通性探测：
 * 连接参数变化时递增单调纪元并清空旧展示桶，避免改回参数后旧结果复活或迟到响应回写。
 */
export function useProfileDraftProbes({
  draft,
  configReady,
  editorBusy,
  effectiveKeyConfigured,
  onTestModel,
}: UseProfileDraftProbesOptions) {
  const [probeBucket, setProbeBucket] = useState<{
    epoch: number;
    keyConfigured: boolean;
    map: Record<string, ModelProbeState>;
  }>({ epoch: 0, keyConfigured: effectiveKeyConfigured, map: {} });

  const mountedRef = useRef(true);
  const probeEpochRef = useRef(0);
  const latestKeyConfiguredRef = useRef(effectiveKeyConfigured);
  const probeSeqRef = useRef<Map<string, number>>(new Map());

  useEffect(() => {
    latestKeyConfiguredRef.current = effectiveKeyConfigured;
  });

  useEffect(() => {
    mountedRef.current = true;
    return () => {
      mountedRef.current = false;
    };
  }, []);

  const canTestDraftModel =
    Boolean(onTestModel) && (draft.preset !== "custom" || draft.baseUrl.trim() !== "");

  function invalidateDialogProbes(nextKeyConfigured = effectiveKeyConfigured) {
    probeEpochRef.current += 1;
    setProbeBucket({
      epoch: probeEpochRef.current,
      keyConfigured: nextKeyConfigured,
      map: {},
    });
  }

  const activeProbeMap =
    probeBucket.keyConfigured === effectiveKeyConfigured ? probeBucket.map : {};

  async function handleTestDraftModel(modelId: string) {
    if (!configReady || editorBusy || !canTestDraftModel || !onTestModel) return;
    const capturedEpoch = probeEpochRef.current;
    const capturedKeyConfigured = effectiveKeyConfigured;
    const seq = (probeSeqRef.current.get(modelId) ?? 0) + 1;
    probeSeqRef.current.set(modelId, seq);

    setProbeBucket((prev) => ({
      epoch: capturedEpoch,
      keyConfigured: capturedKeyConfigured,
      map: {
        ...(prev.epoch === capturedEpoch && prev.keyConfigured === capturedKeyConfigured
          ? prev.map
          : {}),
        [modelId]: { status: "testing" },
      },
    }));

    try {
      const result = await onTestModel(buildTestModelPayloadFromDraft(draft, modelId));
      if (
        !mountedRef.current ||
        probeEpochRef.current !== capturedEpoch ||
        latestKeyConfiguredRef.current !== capturedKeyConfigured ||
        probeSeqRef.current.get(modelId) !== seq
      ) {
        return;
      }
      setProbeBucket((prev) => ({
        epoch: capturedEpoch,
        keyConfigured: capturedKeyConfigured,
        map: {
          ...(prev.epoch === capturedEpoch && prev.keyConfigured === capturedKeyConfigured
            ? prev.map
            : {}),
          [modelId]: { status: "ok", latencyMs: result.latencyMs },
        },
      }));
    } catch (error) {
      if (
        !mountedRef.current ||
        probeEpochRef.current !== capturedEpoch ||
        latestKeyConfiguredRef.current !== capturedKeyConfigured ||
        probeSeqRef.current.get(modelId) !== seq
      ) {
        return;
      }
      setProbeBucket((prev) => ({
        epoch: capturedEpoch,
        keyConfigured: capturedKeyConfigured,
        map: {
          ...(prev.epoch === capturedEpoch && prev.keyConfigured === capturedKeyConfigured
            ? prev.map
            : {}),
          [modelId]: { status: "error", message: normalizeIpcError(error).message },
        },
      }));
    }
  }

  return {
    activeProbeMap,
    canTestDraftModel,
    invalidateDialogProbes,
    handleTestDraftModel,
  };
}
