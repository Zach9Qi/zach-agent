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
  turnContextPreview: string;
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

export type GetPromptAssetsSnapshotInput = { workspaceRoot?: string | null };

export type ImportSkillDirectoryInput = { sourceDir: string; overwrite?: boolean };

export type ImportSkillDirectoryResultDto = {
  skill: SkillSummaryDto;
  fileCount: number;
  totalBytes: number;
  replacedExisting: boolean;
};

export type ListPresetsResultDto = { defaultPresetId?: string; presets: Array<PresetSummaryDto> };

export type OpenPromptAssetsDirInput = { kind: PromptAssetDirKind };

export type PresetAssetDto = {
  id: string;
  name: string;
  description: string;
  scope: PromptAssetScope;
  readonly: boolean;
  enabled: boolean;
  body: string;
  sourcePath?: string;
  defaultModel?: string;
  defaultReasoningEffort?: ReasoningEffort;
  defaultApprovalMode?: ApprovalMode;
  allowedTools?: Array<string>;
  allowedSkills?: Array<string>;
};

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

export type ProfileAssetDto = { enabled: boolean; body: string; sourcePath: string };

export type PromptAssetDeleteInput =
  | { "kind": "profile" }
  | { "kind": "preset"; id: string; scope?: PromptAssetScope | null }
  | { "kind": "rule"; id: string; scope?: PromptAssetScope | null }
  | { "kind": "skill"; id: string; scope?: PromptAssetScope | null }
  | { "kind": "template"; id: string; scope?: PromptAssetScope | null };

export type PromptAssetDirKind = "root" | "presets" | "rules" | "skills" | "templates";

export type PromptAssetSaveInput =
  | { "kind": "profile"; enabled: boolean; body: string }
  | { "kind": "preset"; id: string; name: string; description: string; enabled: boolean; body: string; defaultModel?: string | null; defaultReasoningEffort?: ReasoningEffort | null; defaultApprovalMode?: ApprovalMode | null; allowedTools?: Array<string> | null; allowedSkills?: Array<string> | null }
  | { "kind": "rule"; id: string; title: string; description: string; enabled: boolean; paths: Array<string>; body: string }
  | { "kind": "template"; id: string; title: string; description: string; args: Array<TemplateArgSpecDto>; body: string };

export type PromptAssetScope = "builtin" | "global" | "workspace" | "capability_pack";

export type PromptAssetsSnapshotDto = {
  workspaceRoot?: string;
  workspaceTrusted: boolean;
  settings: PromptSettingsDto;
  profile?: ProfileAssetDto;
  presets: Array<PresetAssetDto>;
  rules: Array<RuleSummaryDto>;
  skills: Array<SkillSummaryDto>;
  templates: Array<TemplateSummaryDto>;
  diagnostics: Array<PromptDiagnosticDto>;
};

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
  | "skill_index_l1";

export type PromptSegmentKind = "static" | "session";

export type PromptSegmentPreviewDto = {
  kind: PromptSegmentKind;
  text: string;
  estimatedTokens: number;
  blockCount: number;
};

export type PromptSettingsDto = {
  defaultPresetId?: string;
  externalInstructionsEnabled: boolean;
  extendedPromptCacheTtl: boolean;
};

export type PromptSourceDto = {
  layer: PromptLayer;
  scope: PromptAssetScope;
  sourcePath: string;
  originalBytes: number;
  keptBytes: number;
  truncated: boolean;
};

export type RuleSummaryDto = {
  id: string;
  title: string;
  description: string;
  enabled: boolean;
  scope: PromptAssetScope;
  readonly: boolean;
  sourcePath: string;
  paths: Array<string>;
  body: string;
};

export type SetSessionPresetInput = { sessionId: string; presetId?: string | null };

export type SkillContextMode = "inline" | "fork";

export type SkillInvocationMode = "auto" | "manual_only";

export type SkillSummaryDto = {
  id: string;
  name: string;
  displayName: string;
  description: string;
  scope: PromptAssetScope;
  readonly: boolean;
  sourcePath: string;
  compatibility?: string;
  icon?: string;
  domains: Array<string>;
  invocation: SkillInvocationMode;
  requiredTools: Array<string>;
  restrictedTools?: Array<string>;
  missingTools: Array<string>;
  contextMode: SkillContextMode;
};

export type SystemPromptBreakdownDto = {
  l0CoreTokens: number;
  presetTokens: number;
  profileTokens: number;
  globalRulesTokens: number;
  workspaceRulesTokens: number;
  skillIndexTokens: number;
  workspaceContextTokens: number;
  totalTokens: number;
};

export type TemplateArgSpecDto = {
  name: string;
  label?: string;
  description?: string;
  defaultValue?: string;
  required: boolean;
};

export type TemplateSummaryDto = {
  id: string;
  title: string;
  description: string;
  scope: PromptAssetScope;
  readonly: boolean;
  sourcePath: string;
  args: Array<TemplateArgSpecDto>;
  body: string;
};

export type UpdatePromptSettingsInput = {
  defaultPresetId?: string | null;
  externalInstructionsEnabled: boolean;
  extendedPromptCacheTtl: boolean;
};
