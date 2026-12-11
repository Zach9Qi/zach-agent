import type { SegmentedOption } from "@/lib/ui/segmented-control";
import type { SelectOption } from "@/lib/ui/select";
import { BUILTIN_TOOLS } from "@/shared/builtin-tools";
import type { ApprovalRiskLevel } from "@/types/ipc-common";
import type {
  BuiltinToolDefaultsDto,
  BuiltinToolPolicyAction,
  CustomPolicyRuleDto,
  PolicyEffectKind,
  WorkspaceBoundary,
} from "@/types/ipc-policy";

export const BUILTIN_POLICY_OPTIONS: readonly SegmentedOption<BuiltinToolPolicyAction>[] = [
  { value: "allow", label: "允许" },
  { value: "ask", label: "询问" },
  { value: "deny", label: "拒绝" },
];

export const POLICY_EFFECT_OPTIONS: readonly SegmentedOption<PolicyEffectKind>[] = [
  { value: "allow", label: "允许" },
  { value: "ask", label: "询问" },
  { value: "deny", label: "拒绝" },
];

export const RISK_LEVEL_OPTIONS: readonly SegmentedOption<ApprovalRiskLevel>[] = [
  { value: "low", label: "低" },
  { value: "medium", label: "中" },
  { value: "high", label: "高" },
];

export const BUILTIN_TOOL_ROWS: ReadonlyArray<{
  key: keyof BuiltinToolDefaultsDto;
  toolName: string;
  label: string;
}> = BUILTIN_TOOLS;

export const CONTROLLED_TOOL_OPTIONS: ReadonlyArray<SelectOption<string>> = BUILTIN_TOOLS.map(
  (tool) => ({ value: tool.toolName, label: tool.label }),
);

export const DEFAULT_BUILTIN_DEFAULTS: BuiltinToolDefaultsDto = {
  fileRead: "allow",
  fileList: "allow",
  fileWrite: "allow",
  fileEdit: "allow",
  terminalExec: "allow",
  terminalList: "allow",
  terminalRead: "allow",
  terminalReadUser: "ask",
  terminalInterrupt: "allow",
};

export const EFFECT_LABELS: Record<PolicyEffectKind, string> = {
  allow: "允许",
  ask: "询问",
  deny: "拒绝",
};

export const BOUNDARY_LABELS: Record<WorkspaceBoundary, string> = {
  inside_workspace: "工作区内",
  outside_workspace: "工作区外",
  any: "任意位置",
};

export const RISK_LABELS: Record<ApprovalRiskLevel, string> = {
  low: "低风险",
  medium: "中风险",
  high: "高风险",
};

export interface RuleDraft {
  editingIndex: number | null;
  id: string;
  effect: PolicyEffectKind;
  riskLevel: ApprovalRiskLevel;
  toolName: string;
  workspaceBoundary: WorkspaceBoundary;
  pathPattern: string;
  commandPattern: string;
  reason: string;
}

export type RuleValidationResult =
  | { ok: true; rule: CustomPolicyRuleDto }
  | { ok: false; message: string };

export function generateRuleId(existing: readonly CustomPolicyRuleDto[]): string {
  const used = new Set(existing.map((r) => r.id));
  for (let i = 1; i <= 999; i += 1) {
    const candidate = `custom-rule-${i}`;
    if (!used.has(candidate)) return candidate;
  }
  return `custom-rule-${Date.now()}`;
}

export function createNewRuleDraft(existing: readonly CustomPolicyRuleDto[]): RuleDraft {
  return {
    editingIndex: null,
    id: generateRuleId(existing),
    effect: "ask",
    riskLevel: "medium",
    toolName: "",
    workspaceBoundary: "inside_workspace",
    pathPattern: "",
    commandPattern: "",
    reason: "",
  };
}

export function createDraftFromRule(rule: CustomPolicyRuleDto, index: number): RuleDraft {
  return {
    editingIndex: index,
    id: rule.id,
    effect: rule.effect,
    riskLevel: rule.riskLevel ?? "medium",
    toolName: rule.toolName ?? "",
    workspaceBoundary: rule.workspaceBoundary,
    pathPattern: rule.pathPattern ?? "",
    commandPattern: rule.commandPattern ?? "",
    reason: rule.reason,
  };
}

export function applyRuleEffectChange(prev: RuleDraft, nextEffect: PolicyEffectKind): RuleDraft {
  const nextTool =
    nextEffect === "allow" &&
    !CONTROLLED_TOOL_OPTIONS.some((opt) => opt.value === prev.toolName)
      ? "file_read"
      : prev.toolName;
  const nextBoundary =
    nextEffect === "allow" && prev.workspaceBoundary === "outside_workspace"
      ? "inside_workspace"
      : prev.workspaceBoundary;
  const nextCommand = nextTool === "terminal_exec" ? prev.commandPattern : "";
  return {
    ...prev,
    effect: nextEffect,
    toolName: nextTool,
    workspaceBoundary: nextBoundary,
    commandPattern: nextCommand,
  };
}

export function applyRuleToolChange(prev: RuleDraft, nextTool: string): RuleDraft {
  return {
    ...prev,
    toolName: nextTool,
    commandPattern: nextTool === "terminal_exec" ? prev.commandPattern : "",
  };
}

export function validateAndBuildCustomRule(draft: RuleDraft): RuleValidationResult {
  const id = draft.id.trim();
  const reason = draft.reason.trim();
  const toolName = draft.toolName.trim();
  const pathPattern = draft.pathPattern.trim();
  const commandPattern = draft.commandPattern.trim();

  if (!id) {
    return { ok: false, message: "规则 ID 不能为空" };
  }
  if (!reason) {
    return { ok: false, message: "规则说明不能为空" };
  }
  if (!toolName && !pathPattern && !commandPattern) {
    return { ok: false, message: "目标工具、路径模式与命令模式至少填写一项" };
  }
  if (commandPattern && toolName !== "terminal_exec") {
    return { ok: false, message: "填写命令模式时目标工具必须选择终端命令" };
  }
  if (
    draft.effect === "allow" &&
    !CONTROLLED_TOOL_OPTIONS.some((opt) => opt.value === toolName)
  ) {
    return { ok: false, message: "允许规则必须指定具体工具" };
  }

  return {
    ok: true,
    rule: {
      id,
      effect: draft.effect,
      ...(draft.effect === "ask" ? { riskLevel: draft.riskLevel } : {}),
      ...(toolName ? { toolName } : {}),
      workspaceBoundary: draft.workspaceBoundary,
      ...(pathPattern ? { pathPattern } : {}),
      ...(commandPattern ? { commandPattern } : {}),
      reason,
    },
  };
}

export function getRuleToolOptions(effect: PolicyEffectKind): SelectOption<string>[] {
  return effect === "allow"
    ? [...CONTROLLED_TOOL_OPTIONS]
    : [{ value: "", label: "全部工具" }, ...CONTROLLED_TOOL_OPTIONS];
}

export function getRuleBoundaryOptions(
  effect: PolicyEffectKind,
): SegmentedOption<WorkspaceBoundary>[] {
  return effect === "allow"
    ? [
        { value: "inside_workspace", label: "工作区内" },
        { value: "any", label: "任意位置" },
      ]
    : [
        { value: "inside_workspace", label: "工作区内" },
        { value: "outside_workspace", label: "工作区外" },
        { value: "any", label: "任意位置" },
      ];
}
