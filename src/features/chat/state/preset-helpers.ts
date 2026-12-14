import { profileAvailableModels } from "@/shared/provider-models";
import type { ApprovalMode } from "@/types/ipc-common";
import type { GetEffectivePromptPreviewInput, PresetSummaryDto } from "@/types/ipc-prompts";
import type { ReasoningEffort, RuntimeStatusDto } from "@/types/ipc-provider";

export interface ResolvedModelTarget {
  readonly profileId: string;
  readonly model: string;
}

export interface PromptPreviewTarget {
  readonly sessionId?: string | null;
  readonly presetId?: string | null;
  readonly workspaceRoot?: string | null;
  readonly approvalMode?: ApprovalMode | null;
}

/**
 * 将预设声明的 `defaultModel` 匹配为当前已配置服务商下的 `(profileId, model)`：
 * 优先精确识别 `<profileId>:<model>`，其次优先命中当前激活服务商、已配置密钥服务商与其余服务商。
 */
export function resolvePresetDefaultModel(
  runtimeStatus: RuntimeStatusDto | null | undefined,
  rawDefaultModel: string | undefined,
): ResolvedModelTarget | null {
  if (!runtimeStatus || !rawDefaultModel) return null;
  const trimmed = rawDefaultModel.trim();
  if (trimmed === "") return null;

  const profiles = runtimeStatus.profiles;
  const colonIdx = trimmed.indexOf(":");
  if (colonIdx > 0) {
    const prefixProfileId = trimmed.slice(0, colonIdx);
    const modelPart = trimmed.slice(colonIdx + 1).trim();
    const matchedProfile = profiles.find((p) => p.id === prefixProfileId);
    if (
      matchedProfile &&
      modelPart !== "" &&
      profileAvailableModels(matchedProfile).includes(modelPart)
    ) {
      return { profileId: matchedProfile.id, model: modelPart };
    }
  }

  const orderedProfiles = [...profiles].sort((a, b) => {
    const aActive = a.id === runtimeStatus.activeProfileId ? 0 : 1;
    const bActive = b.id === runtimeStatus.activeProfileId ? 0 : 1;
    if (aActive !== bActive) return aActive - bActive;
    const aKey = a.apiKeyConfigured ? 0 : 1;
    const bKey = b.apiKeyConfigured ? 0 : 1;
    return aKey - bKey;
  });

  for (const profile of orderedProfiles) {
    if (profileAvailableModels(profile).includes(trimmed)) {
      return { profileId: profile.id, model: trimmed };
    }
  }
  return null;
}

export type PresetEffortResolution =
  | { readonly apply: false }
  | { readonly apply: true; readonly effort: ReasoningEffort | null };

/**
 * 解析预设声明的 `defaultReasoningEffort`：
 * `"none"` 映射为 `null`（关闭思考），其余仅在运行期 `supportedReasoningEfforts` 支持时生效。
 */
export function resolvePresetDefaultEffort(
  runtimeStatus: RuntimeStatusDto | null | undefined,
  rawEffort: ReasoningEffort | undefined,
): PresetEffortResolution {
  if (!runtimeStatus || rawEffort === undefined) {
    return { apply: false };
  }
  if (rawEffort === "none") {
    return { apply: true, effort: null };
  }
  if (runtimeStatus.supportedReasoningEfforts.includes(rawEffort)) {
    return { apply: true, effort: rawEffort };
  }
  return { apply: false };
}

/**
 * 构造 `get_effective_prompt_preview` 入参：
 * 传入 `sessionId` 预览已落库会话时绝不附带 `presetId`/`workspaceRoot`/`approvalMode` 覆盖字段（否则后端报 `INVALID_INPUT`）；
 * 仅在草稿/新会话（无 `sessionId`）时携带草稿上下文字段。
 */
export function buildEffectivePromptPreviewInput(
  target: PromptPreviewTarget | undefined,
): GetEffectivePromptPreviewInput {
  const sid = target?.sessionId?.trim();
  if (sid) {
    return { sessionId: sid };
  }
  const input: GetEffectivePromptPreviewInput = {};
  if (target?.presetId !== undefined) {
    input.presetId = target.presetId;
  }
  if (target?.workspaceRoot !== undefined) {
    input.workspaceRoot = target.workspaceRoot;
  }
  if (target?.approvalMode !== undefined) {
    input.approvalMode = target.approvalMode;
  }
  return input;
}

export interface PresetAppliedRuntimeFlags {
  model: boolean;
  effort: boolean;
}

export interface SyncDraftPresetRuntimeParams {
  selectedPreset: PresetSummaryDto | null;
  reason: "init" | "user_select";
  seq: number;
  getSeq: () => number;
  isDraftStillEligible: () => boolean;
  getLatestStatus: () => RuntimeStatusDto | null | undefined;
  setLatestStatus: (next: RuntimeStatusDto) => void;
  isManualModelOverridden: () => boolean;
  isManualEffortOverridden: () => boolean;
  appliedFlags: PresetAppliedRuntimeFlags;
  onApplyPresetModel?: ((profileId: string, model: string) => Promise<void>) | undefined;
  onApplyPresetReasoningEffort?: ((effort: ReasoningEffort | null) => Promise<void>) | undefined;
  onRestoreChatDefaults?: (() => Promise<RuntimeStatusDto | undefined>) | undefined;
}

/**
 * 同步空白草稿预设声明的推荐模型与思考强度：
 * 若从曾写入运行态的预设切换到未覆盖某一项的新预设/通用（且该项未被手动覆盖），
 * 先恢复全局默认基线并保留另一轴的手动选择，再按顺序叠加目标预设声明项。
 */
export async function syncDraftPresetRuntime({
  selectedPreset,
  reason,
  seq,
  getSeq,
  isDraftStillEligible,
  getLatestStatus,
  setLatestStatus,
  isManualModelOverridden,
  isManualEffortOverridden,
  appliedFlags,
  onApplyPresetModel,
  onApplyPresetReasoningEffort,
  onRestoreChatDefaults,
}: SyncDraftPresetRuntimeParams): Promise<void> {
  const statusSnapshot = getLatestStatus();
  if (!statusSnapshot || !isDraftStillEligible()) return;

  const manualModel = isManualModelOverridden();
  const manualEffort = isManualEffortOverridden();
  const modelTarget = !manualModel
    ? resolvePresetDefaultModel(statusSnapshot, selectedPreset?.defaultModel)
    : null;
  const effortTarget = !manualEffort
    ? resolvePresetDefaultEffort(statusSnapshot, selectedPreset?.defaultReasoningEffort)
    : ({ apply: false } as const);

  const needsModelRestore =
    reason === "user_select" && appliedFlags.model && modelTarget === null && !manualModel;
  const needsEffortRestore =
    reason === "user_select" && appliedFlags.effort && !effortTarget.apply && !manualEffort;
  const shouldRestore = (needsModelRestore || needsEffortRestore) && Boolean(onRestoreChatDefaults);

  if (modelTarget === null && !effortTarget.apply && !shouldRestore) {
    return;
  }

  const isStale = () => getSeq() !== seq || !isDraftStillEligible();

  try {
    if (shouldRestore && onRestoreChatDefaults) {
      const preservedManualModel =
        manualModel && statusSnapshot.activeProfileId && statusSnapshot.activeModel
          ? { profileId: statusSnapshot.activeProfileId, model: statusSnapshot.activeModel }
          : null;
      const preservedManualEffort = manualEffort
        ? (statusSnapshot.reasoningEffort ?? null)
        : undefined;

      const restored = await onRestoreChatDefaults();
      if (restored) {
        setLatestStatus(restored);
      }
      appliedFlags.model = false;
      appliedFlags.effort = false;
      if (isStale()) return;

      const afterRestore = restored ?? getLatestStatus();
      if (
        preservedManualModel &&
        onApplyPresetModel &&
        (afterRestore?.activeProfileId !== preservedManualModel.profileId ||
          afterRestore?.activeModel !== preservedManualModel.model)
      ) {
        await onApplyPresetModel(preservedManualModel.profileId, preservedManualModel.model);
        if (isStale()) return;
      }

      if (
        preservedManualEffort !== undefined &&
        onApplyPresetReasoningEffort &&
        ((restored ?? getLatestStatus())?.reasoningEffort ?? null) !== preservedManualEffort
      ) {
        await onApplyPresetReasoningEffort(preservedManualEffort);
        if (isStale()) return;
      }
    }

    if (modelTarget !== null && onApplyPresetModel && !isManualModelOverridden()) {
      const latest = getLatestStatus();
      if (
        latest?.activeProfileId !== modelTarget.profileId ||
        latest?.activeModel !== modelTarget.model
      ) {
        await onApplyPresetModel(modelTarget.profileId, modelTarget.model);
        appliedFlags.model = true;
      }
      if (isStale()) return;
    }

    if (effortTarget.apply && onApplyPresetReasoningEffort && !isManualEffortOverridden()) {
      const latest = getLatestStatus();
      if ((latest?.reasoningEffort ?? null) !== effortTarget.effort) {
        await onApplyPresetReasoningEffort(effortTarget.effort);
        appliedFlags.effort = true;
      }
    }
  } catch {
    // 预设建议模型/思考回显失败时保持当前可用选型，不阻断预设切换。
  }
}
