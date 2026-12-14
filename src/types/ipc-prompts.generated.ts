// 由 `bun run ipc:sync` 从 crates/runtime-dto 自动生成，不要手改。

import type { ApprovalMode } from "./ipc-common.generated";
import type { ReasoningEffort } from "./ipc-provider.generated";

export type EffectivePromptPreviewDto = {
  cacheKey: string;
  requestedPresetId?: string;
  effectivePreset?: PresetSummaryDto;
  workspaceRoot?: string;
  workspaceTrusted: boolean;
  externalInstructionsEnabled: boolean;
  approvalMode: ApprovalMode;
  localDate: string;
  effectiveTools: Array<string>;
  skillIndex?: Array<EffectiveSkillSummaryDto>;
  contextFingerprint?: string;
  segments: Array<PromptSegmentPreviewDto>;
  breakdown: SystemPromptBreakdownDto;
  sources: Array<PromptSourceDto>;
  diagnostics: Array<PromptDiagnosticDto>;
};

export type EffectiveSkillSummaryDto = {
  id: string;
  displayName: string;
  description: string;
  scope: PromptAssetScope;
  manualOnly: boolean;
};

export type GetEffectivePromptPreviewInput = {
  sessionId?: string | null;
  presetId?: string | null;
  workspaceRoot?: string | null;
  approvalMode?: ApprovalMode | null;
};

export type ListPresetsResultDto = { defaultPresetId?: string; presets: Array<PresetSummaryDto> };

export type PresetSummaryDto = {
  id: string;
  name: string;
  description: string;
  scope: PromptAssetScope;
  readonly: boolean;
  defaultModel?: string;
  defaultReasoningEffort?: ReasoningEffort;
  defaultApprovalMode?: ApprovalMode;
  allowedTools?: Array<string>;
  allowedSkills?: Array<string>;
};

export type PromptAssetScope = "builtin" | "global" | "workspace" | "capability_pack";

export type PromptDiagnosticDto = {
  code: string;
  severity: PromptDiagnosticSeverity;
  message: string;
  sourcePath?: string;
  originalBytes?: number;
  keptBytes?: number;
};

export type PromptDiagnosticSeverity = "info" | "warning" | "error";

export type PromptLayer =
  | "core_l0"
  | "preset_l1"
  | "profile_l1"
  | "global_rules_l1"
  | "workspace_rules_l2"
  | "skill_index_l1"
  | "dynamic_l3";

export type PromptSegmentKind = "static" | "session" | "dynamic";

export type PromptSegmentPreviewDto = {
  kind: PromptSegmentKind;
  text: string;
  estimatedTokens: number;
  blockCount: number;
};

export type PromptSourceDto = {
  layer: PromptLayer;
  scope: PromptAssetScope;
  sourcePath: string;
  originalBytes: number;
  keptBytes: number;
  truncated: boolean;
};

export type SetSessionPresetInput = { sessionId: string; presetId?: string | null };

export type SystemPromptBreakdownDto = {
  l0CoreTokens: number;
  presetTokens: number;
  profileTokens: number;
  globalRulesTokens: number;
  workspaceRulesTokens: number;
  skillIndexTokens: number;
  dynamicTailTokens: number;
  totalTokens: number;
};
