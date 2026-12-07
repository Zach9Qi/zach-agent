import type { SelectOption } from "@/lib/ui/select";
import type { ApprovalRiskLevel } from "@/types/ipc-common";
import type {
  BuiltinToolDefaultsDto,
  BuiltinToolPolicyAction,
  CustomPolicyRuleDto,
  PolicyEffectKind,
  WorkspaceBoundary,
} from "@/types/ipc-policy";

export const BUILTIN_POLICY_OPTIONS: readonly SelectOption<BuiltinToolPolicyAction>[] = [
  { value: "allow", label: "允许（工作区内）" },
  { value: "ask", label: "每次询问" },
  { value: "deny", label: "一律拒绝" },
];

export const POLICY_EFFECT_OPTIONS: readonly SelectOption<PolicyEffectKind>[] = [
  { value: "allow", label: "允许（allow）" },
  { value: "ask", label: "人工询问（ask）" },
  { value: "deny", label: "直接拒绝（deny）" },
];

export const RISK_LEVEL_OPTIONS: readonly SelectOption<ApprovalRiskLevel>[] = [
  { value: "low", label: "低风险（low）" },
  { value: "medium", label: "中风险（medium）" },
  { value: "high", label: "高风险（high）" },
];

export const BUILTIN_TOOL_ROWS: ReadonlyArray<{
  key: keyof BuiltinToolDefaultsDto;
  toolName: string;
  label: string;
  description: string;
}> = [
  {
    key: "fileRead",
    toolName: "file_read",
    label: "读取文件（file_read）",
    description: "工作区内默认策略；越界路径始终触发高风险人工确认",
  },
  {
    key: "fileList",
    toolName: "file_list",
    label: "列举目录（file_list）",
    description: "工作区内默认策略；禁用路径条目自动隐藏",
  },
  {
    key: "fileWrite",
    toolName: "file_write",
    label: "写入文件（file_write）",
    description: "设为“每次询问”时仍可在审批卡点击“始终允许”授予当前会话临时放行",
  },
  {
    key: "fileEdit",
    toolName: "file_edit",
    label: "编辑文件（file_edit）",
    description: "设为“一律拒绝”时工作区内与越界调用均直接拦截",
  },
  {
    key: "terminalExec",
    toolName: "terminal_exec",
    label: "受控终端（terminal_exec）",
    description: "受高危命令拒绝基线与越界工作目录高风险审批双重保护",
  },
];

export const CONTROLLED_TOOL_OPTIONS: ReadonlyArray<{ value: string; label: string }> = [
  { value: "file_read", label: "file_read（读取文件）" },
  { value: "file_list", label: "file_list（列举目录）" },
  { value: "file_write", label: "file_write（写入文件）" },
  { value: "file_edit", label: "file_edit（编辑文件）" },
  { value: "terminal_exec", label: "terminal_exec（受控终端）" },
];

export const DEFAULT_BUILTIN_DEFAULTS: BuiltinToolDefaultsDto = {
  fileRead: "allow",
  fileList: "allow",
  fileWrite: "allow",
  fileEdit: "allow",
  terminalExec: "allow",
};

const EFFECT_LABELS: Record<PolicyEffectKind, string> = {
  allow: "允许",
  ask: "询问",
  deny: "拒绝",
};

const BOUNDARY_LABELS: Record<WorkspaceBoundary, string> = {
  inside_workspace: "仅工作区内",
  outside_workspace: "仅工作区外",
  any: "任意位置",
};

const RISK_LABELS: Record<ApprovalRiskLevel, string> = {
  low: "低风险",
  medium: "中风险",
  high: "高风险",
};

export const RULE_FIELD_CLASS =
  "h-8 w-56 max-w-full rounded-sm border border-border-strong bg-surface-canvas px-2.5 text-ui text-fg placeholder:text-fg-tertiary focus-visible:ring-2 focus-visible:ring-accent focus-visible:outline-none disabled:pointer-events-none disabled:opacity-50";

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
    return { ok: false, message: "填写命令模式时目标工具必须选择 terminal_exec" };
  }
  if (
    draft.effect === "allow" &&
    !CONTROLLED_TOOL_OPTIONS.some((opt) => opt.value === toolName)
  ) {
    return { ok: false, message: "允许规则必须精确指定 5 个内置受控工具之一" };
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
): SelectOption<WorkspaceBoundary>[] {
  return effect === "allow"
    ? [
        { value: "inside_workspace", label: "仅工作区内" },
        { value: "any", label: "任意位置" },
      ]
    : [
        { value: "inside_workspace", label: "仅工作区内" },
        { value: "outside_workspace", label: "仅工作区外" },
        { value: "any", label: "任意位置" },
      ];
}

export function summarizeRule(rule: CustomPolicyRuleDto): string {
  const parts: string[] = [
    rule.effect === "ask" && rule.riskLevel
      ? `${EFFECT_LABELS[rule.effect]}（${RISK_LABELS[rule.riskLevel]}）`
      : EFFECT_LABELS[rule.effect],
    rule.toolName ? `工具：${rule.toolName}` : "全部工具",
    BOUNDARY_LABELS[rule.workspaceBoundary],
  ];
  if (rule.pathPattern) parts.push(`路径：${rule.pathPattern}`);
  if (rule.commandPattern) parts.push(`命令：${rule.commandPattern}`);
  return `${parts.join(" · ")} — ${rule.reason}`;
}
