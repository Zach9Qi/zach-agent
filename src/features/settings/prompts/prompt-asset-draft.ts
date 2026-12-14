import { isReservedTemplateSlug } from "@/shared/prompt-template";
import type { SelectOption } from "@/lib/ui/select";
import type { ApprovalMode } from "@/types/ipc-common";
import type {
  PresetAssetDto,
  PromptAssetSaveInput,
  PromptAssetScope,
  PromptDiagnosticDto,
  RuleSummaryDto,
} from "@/types/ipc-prompts";
import type { ReasoningEffort } from "@/types/ipc-provider";

/** 设置页「指令与技能」子视图标识。 */
export type PromptAssetsSubTab = "presets" | "rules" | "skills" | "templates";

export const GENERAL_PRESET_VALUE = "__general__";
export const UNSET_SELECT_VALUE = "__unset__";

export type PresetApprovalSelectValue = typeof UNSET_SELECT_VALUE | ApprovalMode;
export type PresetEffortSelectValue = typeof UNSET_SELECT_VALUE | ReasoningEffort;

export const APPROVAL_MODE_SELECT_OPTIONS: readonly SelectOption<PresetApprovalSelectValue>[] = [
  { value: UNSET_SELECT_VALUE, label: "不指定" },
  { value: "read_only", label: "仅查看" },
  { value: "auto_edit", label: "标准协作" },
  { value: "full_auto", label: "完全自主" },
];

export const REASONING_EFFORT_SELECT_OPTIONS: readonly SelectOption<PresetEffortSelectValue>[] = [
  { value: UNSET_SELECT_VALUE, label: "不指定" },
  { value: "none", label: "关闭" },
  { value: "minimal", label: "极简" },
  { value: "low", label: "低" },
  { value: "medium", label: "中" },
  { value: "high", label: "高" },
  { value: "xhigh", label: "极高" },
  { value: "max", label: "最大" },
];

const APPROVAL_MODE_LABELS: Readonly<Record<ApprovalMode, string>> = {
  read_only: "仅查看",
  auto_edit: "标准协作",
  full_auto: "完全自主",
};

const EFFORT_LABELS: Readonly<Record<ReasoningEffort, string>> = {
  none: "关闭",
  minimal: "极简",
  low: "低",
  medium: "中",
  high: "高",
  xhigh: "极高",
  max: "最大",
};

const ASSET_SLUG_RE = /^[a-z0-9][a-z0-9_-]{0,63}$/;
const WINDOWS_RESERVED_NAMES = new Set([
  "CON",
  "PRN",
  "AUX",
  "NUL",
  "COM1",
  "COM2",
  "COM3",
  "COM4",
  "COM5",
  "COM6",
  "COM7",
  "COM8",
  "COM9",
  "LPT1",
  "LPT2",
  "LPT3",
  "LPT4",
  "LPT5",
  "LPT6",
  "LPT7",
  "LPT8",
  "LPT9",
]);

/** 校验自定义预设、规则或快捷模板 ID（对齐后端 `validate_asset_slug` 与内置保留 ID 约束）。 */
export function validateAssetSlug(raw: string, kind: "preset" | "rule" | "template"): string | null {
  const id = raw.trim();
  if (!id) {
    if (kind === "preset") return "请输入预设 ID";
    return kind === "rule" ? "请输入规则 ID" : "请输入模板 ID";
  }
  if (id.length > 64) {
    return "ID 长度不能超过 64 个字符";
  }
  if (!ASSET_SLUG_RE.test(id)) {
    return "ID 须以小写字母或数字开头，仅含小写字母、数字、连字符或下划线";
  }
  const stem = (id.split(".")[0] ?? "").toUpperCase();
  if (WINDOWS_RESERVED_NAMES.has(stem)) {
    return `ID「${id}」为系统保留名称，请更换`;
  }
  if (kind === "preset" && id === "code-assistant") {
    return "内置只读预设 code-assistant 不可覆写，请使用其他 ID";
  }
  if (kind === "template" && isReservedTemplateSlug(id)) {
    return `模板 ID「${id}」与系统保留斜杠命令冲突，请使用其他 ID`;
  }
  return null;
}

/** 按给定名称与已有 ID 集合生成不冲突的合法 slug。 */
export function generateUniqueAssetSlug(
  rawName: string,
  existingIds: readonly string[],
  fallbackPrefix: string,
): string {
  const used = new Set(existingIds);
  const ascii = rawName
    .trim()
    .toLowerCase()
    .replace(/[^a-z0-9_-]+/g, "-")
    .replace(/^[^a-z0-9]+|[-_]+$/g, "")
    .slice(0, 56);
  const stem = (ascii.split(".")[0] ?? "").toUpperCase();
  const base = ascii && !WINDOWS_RESERVED_NAMES.has(stem) ? ascii : fallbackPrefix;
  if (!used.has(base) && base !== "code-assistant") {
    return base;
  }
  for (let i = 2; i <= 999; i += 1) {
    const candidate = `${base}-${i}`.slice(0, 64);
    if (!used.has(candidate) && candidate !== "code-assistant") {
      return candidate;
    }
  }
  return `${fallbackPrefix}-${Date.now()}`.slice(0, 64);
}

function parseCommaList(raw: string): string[] {
  return raw
    .split(/[,\n]/)
    .map((item) => item.trim())
    .filter((item, idx, arr) => item.length > 0 && arr.indexOf(item) === idx);
}

function formatCommaList(items?: readonly string[]): string {
  return items && items.length > 0 ? items.join(", ") : "";
}

export function hasControlChars(text: string): boolean {
  for (let i = 0; i < text.length; i += 1) {
    const code = text.charCodeAt(i);
    if (code < 32 || code === 127) return true;
  }
  return false;
}

export interface PresetDraft {
  id: string;
  idTouched: boolean;
  name: string;
  description: string;
  enabled: boolean;
  body: string;
  defaultModel: string;
  defaultReasoningEffort: PresetEffortSelectValue;
  defaultApprovalMode: PresetApprovalSelectValue;
  allowedToolsInput: string;
  allowedSkillsInput: string;
}

export function createPresetDraft(presets: readonly PresetAssetDto[]): PresetDraft {
  return {
    id: generateUniqueAssetSlug("", presets.map((p) => p.id), "preset"),
    idTouched: false,
    name: "",
    description: "",
    enabled: true,
    body: "",
    defaultModel: "",
    defaultReasoningEffort: UNSET_SELECT_VALUE,
    defaultApprovalMode: UNSET_SELECT_VALUE,
    allowedToolsInput: "",
    allowedSkillsInput: "",
  };
}

export function createDuplicatePresetDraft(
  source: PresetAssetDto,
  presets: readonly PresetAssetDto[],
): PresetDraft {
  return {
    id: generateUniqueAssetSlug(`${source.id}-copy`, presets.map((p) => p.id), "preset"),
    idTouched: true,
    name: `${source.name}（副本）`,
    description: source.description,
    enabled: true,
    body: source.body,
    defaultModel: source.defaultModel ?? "",
    defaultReasoningEffort: source.defaultReasoningEffort ?? UNSET_SELECT_VALUE,
    defaultApprovalMode: source.defaultApprovalMode ?? UNSET_SELECT_VALUE,
    allowedToolsInput: formatCommaList(source.allowedTools),
    allowedSkillsInput: formatCommaList(source.allowedSkills),
  };
}

export function createEditPresetDraft(preset: PresetAssetDto): PresetDraft {
  return {
    id: preset.id,
    idTouched: true,
    name: preset.name,
    description: preset.description,
    enabled: preset.enabled,
    body: preset.body,
    defaultModel: preset.defaultModel ?? "",
    defaultReasoningEffort: preset.defaultReasoningEffort ?? UNSET_SELECT_VALUE,
    defaultApprovalMode: preset.defaultApprovalMode ?? UNSET_SELECT_VALUE,
    allowedToolsInput: formatCommaList(preset.allowedTools),
    allowedSkillsInput: formatCommaList(preset.allowedSkills),
  };
}

export function hasPresetAdvancedOverrides(draft: PresetDraft): boolean {
  return (
    draft.defaultModel.trim() !== "" ||
    draft.defaultReasoningEffort !== UNSET_SELECT_VALUE ||
    draft.defaultApprovalMode !== UNSET_SELECT_VALUE ||
    draft.allowedToolsInput.trim() !== "" ||
    draft.allowedSkillsInput.trim() !== ""
  );
}

export function buildSavePresetInput(
  draft: PresetDraft,
  isNew: boolean,
  existingIds: readonly string[],
): { ok: true; input: PromptAssetSaveInput } | { ok: false; message: string } {
  const id = draft.id.trim();
  const slugErr = validateAssetSlug(id, "preset");
  if (slugErr) {
    return { ok: false, message: slugErr };
  }
  if (isNew && existingIds.includes(id)) {
    return { ok: false, message: `预设 ID「${id}」已存在，请更换标识` };
  }
  const name = draft.name.trim();
  if (!name) {
    return { ok: false, message: "请输入预设名称" };
  }
  if (hasControlChars(name)) {
    return { ok: false, message: "预设名称不能包含换行或控制字符" };
  }
  const defaultModel = draft.defaultModel.trim();
  if (defaultModel && hasControlChars(defaultModel)) {
    return { ok: false, message: "默认模型不能包含换行或控制字符" };
  }
  const allowedTools = parseCommaList(draft.allowedToolsInput);
  const allowedSkills = parseCommaList(draft.allowedSkillsInput);
  return {
    ok: true,
    input: {
      kind: "preset",
      id,
      name,
      description: draft.description.trim(),
      enabled: draft.enabled,
      body: draft.body,
      defaultModel: defaultModel || null,
      defaultReasoningEffort:
        draft.defaultReasoningEffort === UNSET_SELECT_VALUE ? null : draft.defaultReasoningEffort,
      defaultApprovalMode:
        draft.defaultApprovalMode === UNSET_SELECT_VALUE ? null : draft.defaultApprovalMode,
      allowedTools: allowedTools.length > 0 ? allowedTools : null,
      allowedSkills: allowedSkills.length > 0 ? allowedSkills : null,
    },
  };
}

export interface RuleDraft {
  id: string;
  idTouched: boolean;
  title: string;
  description: string;
  enabled: boolean;
  pathsInput: string;
  body: string;
}

export function createRuleDraft(rules: readonly RuleSummaryDto[]): RuleDraft {
  const globalIds = rules.filter((r) => r.scope === "global").map((r) => r.id);
  return {
    id: generateUniqueAssetSlug("", globalIds, "rule"),
    idTouched: false,
    title: "",
    description: "",
    enabled: true,
    pathsInput: "",
    body: "",
  };
}

export function createEditRuleDraft(rule: RuleSummaryDto): RuleDraft {
  return {
    id: rule.id,
    idTouched: true,
    title: rule.title,
    description: rule.description,
    enabled: rule.enabled,
    pathsInput: formatCommaList(rule.paths),
    body: rule.body,
  };
}

export function buildSaveRuleInput(
  draft: RuleDraft,
  isNew: boolean,
  existingGlobalIds: readonly string[],
): { ok: true; input: PromptAssetSaveInput } | { ok: false; message: string } {
  const id = draft.id.trim();
  const slugErr = validateAssetSlug(id, "rule");
  if (slugErr) {
    return { ok: false, message: slugErr };
  }
  if (isNew && existingGlobalIds.includes(id)) {
    return { ok: false, message: `规则 ID「${id}」已存在，请更换标识` };
  }
  const title = draft.title.trim();
  if (!title) {
    return { ok: false, message: "请输入规则标题" };
  }
  if (hasControlChars(title)) {
    return { ok: false, message: "规则标题不能包含换行或控制字符" };
  }
  return {
    ok: true,
    input: {
      kind: "rule",
      id,
      title,
      description: draft.description.trim(),
      enabled: draft.enabled,
      paths: parseCommaList(draft.pathsInput),
      body: draft.body,
    },
  };
}

export function formatPresetSummaryMeta(preset: PresetAssetDto): string | null {
  const parts: string[] = [];
  if (preset.defaultModel) parts.push(`模型：${preset.defaultModel}`);
  if (preset.defaultReasoningEffort) parts.push(`思考：${EFFORT_LABELS[preset.defaultReasoningEffort]}`);
  if (preset.defaultApprovalMode) parts.push(`权限：${APPROVAL_MODE_LABELS[preset.defaultApprovalMode]}`);
  if (preset.allowedTools && preset.allowedTools.length > 0) {
    parts.push(`工具白名单 ${preset.allowedTools.length} 项`);
  }
  if (preset.allowedSkills && preset.allowedSkills.length > 0) {
    parts.push(`技能白名单 ${preset.allowedSkills.length} 项`);
  }
  return parts.length > 0 ? parts.join(" · ") : null;
}

export function splitAssetsByScope<T extends { scope: PromptAssetScope; readonly: boolean }>(
  items: readonly T[],
): {
  globalItems: T[];
  readonlyItems: T[];
} {
  const globalItems: T[] = [];
  const readonlyItems: T[] = [];
  for (const item of items) {
    if (item.scope === "global" && !item.readonly) {
      globalItems.push(item);
    } else {
      readonlyItems.push(item);
    }
  }
  return { globalItems, readonlyItems };
}

export function splitRulesByScope(rules: readonly RuleSummaryDto[]): {
  globalRules: RuleSummaryDto[];
  workspaceRules: RuleSummaryDto[];
} {
  const { globalItems, readonlyItems } = splitAssetsByScope(rules);
  return { globalRules: globalItems, workspaceRules: readonlyItems };
}

const PRESET_DIAGNOSTIC_CODES = new Set(["preset_missing", "preset_id_conflict", "profile_truncated"]);
const SKILL_DIAGNOSTIC_CODES = new Set(["skill_missing_tools", "skill_id_conflict"]);
const TEMPLATE_DIAGNOSTIC_CODES = new Set(["template_id_conflict"]);
const SKILL_PATH_ROOTS = ["skills", ".zach/skills", ".agents/skills", ".claude/skills"];
const TEMPLATE_PATH_ROOTS = ["templates", ".zach/templates"];

function matchesPathRoot(sourcePath: string | undefined, roots: readonly string[]): boolean {
  if (!sourcePath) return false;
  return roots.some((root) => sourcePath === root || sourcePath.startsWith(`${root}/`));
}

export function partitionDiagnostics(diagnostics: readonly PromptDiagnosticDto[]): {
  presetDiagnostics: PromptDiagnosticDto[];
  ruleDiagnostics: PromptDiagnosticDto[];
  skillDiagnostics: PromptDiagnosticDto[];
  templateDiagnostics: PromptDiagnosticDto[];
} {
  const presetDiagnostics: PromptDiagnosticDto[] = [];
  const ruleDiagnostics: PromptDiagnosticDto[] = [];
  const skillDiagnostics: PromptDiagnosticDto[] = [];
  const templateDiagnostics: PromptDiagnosticDto[] = [];
  for (const item of diagnostics) {
    if (
      PRESET_DIAGNOSTIC_CODES.has(item.code) ||
      item.sourcePath === "profile.md" ||
      item.sourcePath?.startsWith("presets/")
    ) {
      presetDiagnostics.push(item);
    } else if (SKILL_DIAGNOSTIC_CODES.has(item.code) || matchesPathRoot(item.sourcePath, SKILL_PATH_ROOTS)) {
      skillDiagnostics.push(item);
    } else if (
      TEMPLATE_DIAGNOSTIC_CODES.has(item.code) ||
      matchesPathRoot(item.sourcePath, TEMPLATE_PATH_ROOTS)
    ) {
      templateDiagnostics.push(item);
    } else {
      ruleDiagnostics.push(item);
    }
  }
  return { presetDiagnostics, ruleDiagnostics, skillDiagnostics, templateDiagnostics };
}

export function formatDiagnosticMeta(diag: PromptDiagnosticDto): string | null {
  const parts: string[] = [];
  if (diag.sourcePath) parts.push(diag.sourcePath);
  if (diag.originalBytes !== undefined && diag.keptBytes !== undefined) {
    parts.push(`已保留 ${diag.keptBytes} / ${diag.originalBytes} 字节`);
  }
  return parts.length > 0 ? parts.join(" · ") : null;
}
