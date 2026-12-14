import TriangleAlert from "~icons/lucide/triangle-alert";
import { useEffect, useRef, useState } from "react";

import { SegmentedControl, type SegmentedOption } from "@/lib/ui/segmented-control";
import { Select, type SelectOption } from "@/lib/ui/select";
import { normalizeIpcError } from "@/services/chat";
import { profileAvailableModels } from "@/shared/provider-models";
import { SettingsGroup, SettingsRow } from "@/shared/settings-group";
import type { IpcError } from "@/types/ipc-common";
import type {
  DefaultModelMode,
  ModelRefDto,
  ReasoningEffort,
  RuntimeStatusDto,
  SetDefaultModelPolicyInput,
} from "@/types/ipc-provider";

import { DefaultModelPicker } from "./DefaultModelPicker";

type DefaultEffortSelectValue = "off" | "low" | "medium" | "high" | "xhigh" | "max";

const DEFAULT_MODEL_MODE_OPTIONS: readonly SegmentedOption<DefaultModelMode>[] = [
  { value: "recent", label: "最近使用" },
  { value: "manual", label: "指定模型" },
];

const DEFAULT_EFFORT_OPTIONS: readonly SelectOption<DefaultEffortSelectValue>[] = [
  { value: "off", label: "关闭" },
  { value: "low", label: "低" },
  { value: "medium", label: "中" },
  { value: "high", label: "高" },
  { value: "xhigh", label: "极高" },
  { value: "max", label: "最大" },
];

function toEffortSelectValue(effort: ReasoningEffort | null): DefaultEffortSelectValue {
  if (effort === null || effort === "none") return "off";
  if (effort === "minimal") return "low";
  return effort;
}

function fromEffortSelectValue(value: DefaultEffortSelectValue): ReasoningEffort | null {
  return value === "off" ? null : value;
}

export interface DefaultModelAndReasoningGroupProps {
  isDesktop: boolean;
  runtimeStatus: RuntimeStatusDto | null;
  onSetDefaultModelPolicy: (
    input: SetDefaultModelPolicyInput,
  ) => Promise<RuntimeStatusDto | undefined>;
  onSetDefaultReasoningEffort: (
    effort: ReasoningEffort | null,
  ) => Promise<RuntimeStatusDto | undefined>;
}

export function DefaultModelAndReasoningGroup({
  isDesktop,
  runtimeStatus,
  onSetDefaultModelPolicy,
  onSetDefaultReasoningEffort,
}: DefaultModelAndReasoningGroupProps) {
  const hasRuntime = runtimeStatus !== null;
  const profiles = runtimeStatus?.profiles ?? [];
  const persistedMode: DefaultModelMode = runtimeStatus?.defaultModelMode ?? "recent";
  const persistedDefaultModel: ModelRefDto | null = runtimeStatus?.defaultModel ?? null;
  const persistedEffort: ReasoningEffort | null = runtimeStatus
    ? runtimeStatus.defaultReasoningEffort
    : "high";

  const policySourceKey = hasRuntime
    ? `${persistedMode}:${
        persistedDefaultModel
          ? `${persistedDefaultModel.profileId}::${persistedDefaultModel.model}`
          : "null"
      }`
    : "none";
  const effortSourceKey = hasRuntime ? (persistedEffort ?? "off") : "none";

  const [committedPolicy, setCommittedPolicy] = useState<{
    sourceKey: string;
    mode: DefaultModelMode;
    defaultModel: ModelRefDto | null;
  } | null>(null);
  const [manualDraftSourceKey, setManualDraftSourceKey] = useState<string | null>(null);
  const [pendingPolicy, setPendingPolicy] = useState<{
    mode: DefaultModelMode;
    defaultModel: ModelRefDto | null;
  } | null>(null);

  const [committedEffort, setCommittedEffort] = useState<{
    sourceKey: string;
    effort: ReasoningEffort | null;
  } | null>(null);
  const [pendingEffort, setPendingEffort] = useState<{ effort: ReasoningEffort | null } | null>(
    null,
  );
  const [error, setError] = useState<IpcError | null>(null);

  const mountedRef = useRef(true);
  useEffect(() => {
    mountedRef.current = true;
    return () => {
      mountedRef.current = false;
    };
  }, []);

  const activeCommittedPolicy =
    committedPolicy && committedPolicy.sourceKey === policySourceKey ? committedPolicy : null;
  const effectiveMode =
    pendingPolicy?.mode ?? activeCommittedPolicy?.mode ?? persistedMode;
  const effectiveDefaultModel = pendingPolicy
    ? pendingPolicy.defaultModel
    : activeCommittedPolicy
      ? activeCommittedPolicy.defaultModel
      : persistedDefaultModel;
  const inManualDraft =
    manualDraftSourceKey === policySourceKey && effectiveMode === "recent";
  const displayMode: DefaultModelMode = inManualDraft ? "manual" : effectiveMode;
  const displayDefaultModel: ModelRefDto | null = inManualDraft ? null : effectiveDefaultModel;
  const isManualInvalidated =
    effectiveMode === "manual" && effectiveDefaultModel === null;

  const activeCommittedEffort =
    committedEffort && committedEffort.sourceKey === effortSourceKey ? committedEffort : null;
  const effectiveEffort = pendingEffort
    ? pendingEffort.effort
    : activeCommittedEffort
      ? activeCommittedEffort.effort
      : persistedEffort;
  const displayEffortValue = toEffortSelectValue(effectiveEffort);

  const configReady = isDesktop && hasRuntime;
  const savingPolicy = pendingPolicy !== null;
  const savingEffort = pendingEffort !== null;
  const hasAnyAvailableModel = profiles.some((p) => profileAvailableModels(p).length > 0);

  async function handleModeChange(nextMode: DefaultModelMode) {
    if (!configReady || savingPolicy || nextMode === displayMode) return;
    setError(null);

    if (nextMode === "manual") {
      // 从「最近使用」切到「指定模型」时仅进入本地草稿态，选定具体模型前不向后端发送非法 null 载荷。
      setManualDraftSourceKey(policySourceKey);
      return;
    }

    if (inManualDraft) {
      setManualDraftSourceKey(null);
      return;
    }

    setPendingPolicy({ mode: "recent", defaultModel: null });
    try {
      const updated = await onSetDefaultModelPolicy({ mode: "recent", defaultModel: null });
      if (!mountedRef.current) return;
      if (updated) {
        setCommittedPolicy({
          sourceKey: policySourceKey,
          mode: updated.defaultModelMode,
          defaultModel: updated.defaultModel,
        });
        setManualDraftSourceKey(null);
      }
    } catch (err) {
      if (mountedRef.current) {
        setError(normalizeIpcError(err));
      }
    } finally {
      if (mountedRef.current) {
        setPendingPolicy(null);
      }
    }
  }

  async function handleSelectManualModel(ref: ModelRefDto) {
    if (!configReady || savingPolicy) return;
    if (
      !inManualDraft &&
      effectiveMode === "manual" &&
      effectiveDefaultModel?.profileId === ref.profileId &&
      effectiveDefaultModel?.model === ref.model
    ) {
      return;
    }

    setError(null);
    setPendingPolicy({ mode: "manual", defaultModel: ref });
    try {
      const updated = await onSetDefaultModelPolicy({ mode: "manual", defaultModel: ref });
      if (!mountedRef.current) return;
      if (updated) {
        setCommittedPolicy({
          sourceKey: policySourceKey,
          mode: updated.defaultModelMode,
          defaultModel: updated.defaultModel,
        });
        setManualDraftSourceKey(null);
      }
    } catch (err) {
      if (mountedRef.current) {
        setError(normalizeIpcError(err));
      }
    } finally {
      if (mountedRef.current) {
        setPendingPolicy(null);
      }
    }
  }

  async function handleEffortChange(nextValue: DefaultEffortSelectValue) {
    if (!configReady || savingEffort) return;
    const nextEffort = fromEffortSelectValue(nextValue);
    if (nextEffort === effectiveEffort) return;

    setError(null);
    setPendingEffort({ effort: nextEffort });
    try {
      const updated = await onSetDefaultReasoningEffort(nextEffort);
      if (!mountedRef.current) return;
      if (updated) {
        setCommittedEffort({
          sourceKey: effortSourceKey,
          effort: updated.defaultReasoningEffort,
        });
      }
    } catch (err) {
      if (mountedRef.current) {
        setError(normalizeIpcError(err));
      }
    } finally {
      if (mountedRef.current) {
        setPendingEffort(null);
      }
    }
  }

  return (
    <div className="space-y-2">
      <SettingsGroup title="默认模型与思考">
        <SettingsRow
          kind="action"
          label="默认模型"
          control={(ids) => (
            <SegmentedControl
              {...ids}
              aria-label="默认模型"
              size="md"
              value={displayMode}
              options={DEFAULT_MODEL_MODE_OPTIONS}
              disabled={!configReady || savingPolicy}
              onValueChange={(next) => void handleModeChange(next)}
            />
          )}
        />

        {displayMode === "manual" && (
          <SettingsRow
            label="指定模型"
            control={(ids) => (
              <DefaultModelPicker
                {...ids}
                value={displayDefaultModel}
                profiles={profiles}
                disabled={!configReady || savingPolicy || !hasAnyAvailableModel}
                placeholder={hasAnyAvailableModel ? "请选择默认模型" : "暂无可选模型"}
                onSelect={(ref) => void handleSelectManualModel(ref)}
              />
            )}
          />
        )}

        {displayMode === "manual" && isManualInvalidated && (
          <div
            role="status"
            className="flex items-start gap-2 bg-warning-soft px-4 py-2.5 text-meta text-warning"
          >
            <TriangleAlert size={14} strokeWidth={1.6} aria-hidden className="mt-0.5 shrink-0" />
            <span>原指定的默认模型已失效，请重新指定</span>
          </div>
        )}

        {displayMode === "manual" && !isManualInvalidated && !hasAnyAvailableModel && configReady && (
          <div className="bg-surface-subtle px-4 py-2.5 text-meta text-fg-secondary">
            暂无可选模型，请先添加服务商并同步或添加模型
          </div>
        )}

        <SettingsRow
          label="默认思考等级"
          control={(ids) => (
            <Select
              {...ids}
              size="md"
              value={displayEffortValue}
              options={DEFAULT_EFFORT_OPTIONS}
              disabled={!configReady || savingEffort}
              onValueChange={(next) => void handleEffortChange(next)}
            />
          )}
        />
      </SettingsGroup>

      {error && (
        <div role="alert" className="rounded-sm bg-danger-soft px-3 py-2 text-ui text-danger">
          {error.message}
        </div>
      )}
    </div>
  );
}
