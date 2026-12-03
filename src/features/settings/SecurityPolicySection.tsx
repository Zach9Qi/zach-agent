import { ChevronUp, Pencil, Plus, RotateCcw, Shield, Trash2, X } from "lucide-react";
import { useState, type FormEvent } from "react";

import { Button } from "@/lib/ui/button";
import { Select, type SelectOption } from "@/lib/ui/select";
import { SettingsGroup, SettingsRow } from "@/lib/ui/settings-group";
import { normalizeIpcError } from "@/services/chat";
import type {
  ApprovalRiskLevel,
  BuiltinToolDefaultsDto,
  BuiltinToolPolicyAction,
  CustomPolicyRuleDto,
  IpcError,
  PolicyEffectKind,
  SaveSecurityPolicyInput,
  SecurityPolicyDto,
  WorkspaceBoundary,
} from "@/types/chat";

import {
  matchSettingsQuery,
  SECURITY_BASELINE_KEYWORDS,
  SECURITY_BUILTIN_KEYWORDS,
  SECURITY_CUSTOM_RULES_KEYWORDS,
  SECURITY_DENIED_PATHS_KEYWORDS,
  tokenizeQuery,
} from "./settings-index";

export interface SecurityPolicySectionProps {
  isDesktop: boolean;
  policy: SecurityPolicyDto | null;
  policyLoading: boolean;
  policyError: IpcError | null;
  searchQuery?: string;
  onSavePolicy: (input: SaveSecurityPolicyInput) => Promise<void>;
}

const BUILTIN_POLICY_OPTIONS: readonly SelectOption<BuiltinToolPolicyAction>[] = [
  { value: "allow", label: "允许（工作区内）" },
  { value: "ask", label: "每次询问" },
  { value: "deny", label: "一律拒绝" },
];

const POLICY_EFFECT_OPTIONS: readonly SelectOption<PolicyEffectKind>[] = [
  { value: "allow", label: "允许（allow）" },
  { value: "ask", label: "人工询问（ask）" },
  { value: "deny", label: "直接拒绝（deny）" },
];

const RISK_LEVEL_OPTIONS: readonly SelectOption<ApprovalRiskLevel>[] = [
  { value: "low", label: "低风险（low）" },
  { value: "medium", label: "中风险（medium）" },
  { value: "high", label: "高风险（high）" },
];

const BUILTIN_TOOL_ROWS: ReadonlyArray<{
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

const CONTROLLED_TOOL_OPTIONS: ReadonlyArray<{ value: string; label: string }> = [
  { value: "file_read", label: "file_read（读取文件）" },
  { value: "file_list", label: "file_list（列举目录）" },
  { value: "file_write", label: "file_write（写入文件）" },
  { value: "file_edit", label: "file_edit（编辑文件）" },
  { value: "terminal_exec", label: "terminal_exec（受控终端）" },
];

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

const FIELD_CLASS =
  "h-8 w-64 max-w-full rounded-sm border border-border-strong bg-surface-canvas px-2.5 text-ui text-fg placeholder:text-fg-tertiary focus-visible:ring-2 focus-visible:ring-accent focus-visible:outline-none disabled:pointer-events-none disabled:opacity-50";

interface RuleDraft {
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

function generateRuleId(existing: readonly CustomPolicyRuleDto[]): string {
  const used = new Set(existing.map((r) => r.id));
  for (let i = 1; i <= 999; i += 1) {
    const candidate = `custom-rule-${i}`;
    if (!used.has(candidate)) return candidate;
  }
  return `custom-rule-${Date.now()}`;
}

function createNewRuleDraft(existing: readonly CustomPolicyRuleDto[]): RuleDraft {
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

function createDraftFromRule(rule: CustomPolicyRuleDto, index: number): RuleDraft {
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

function summarizeRule(rule: CustomPolicyRuleDto): string {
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

export function SecurityPolicySection({
  isDesktop,
  policy,
  policyLoading,
  policyError,
  searchQuery = "",
  onSavePolicy,
}: SecurityPolicySectionProps) {
  const [builtinDraft, setBuiltinDraft] = useState<BuiltinToolDefaultsDto | null>(null);
  const [customRulesDraft, setCustomRulesDraft] = useState<CustomPolicyRuleDto[] | null>(null);
  const [deniedPatternsDraft, setDeniedPatternsDraft] = useState<string[] | null>(null);
  const [ruleDraft, setRuleDraft] = useState<RuleDraft | null>(null);
  const [newDeniedPattern, setNewDeniedPattern] = useState("");
  const [saving, setSaving] = useState(false);
  const [saveError, setSaveError] = useState<IpcError | null>(null);
  const [ruleError, setRuleError] = useState<string | null>(null);
  const [feedback, setFeedback] = useState<string | null>(null);

  const policyReady = isDesktop && policy !== null;
  const builtinDefaults: BuiltinToolDefaultsDto = builtinDraft ??
    policy?.builtinDefaults ?? {
      fileRead: "allow",
      fileList: "allow",
      fileWrite: "ask",
      fileEdit: "ask",
      terminalExec: "ask",
    };
  const customRules = customRulesDraft ?? policy?.customRules ?? [];
  const deniedPatterns = deniedPatternsDraft ?? policy?.deniedPathPatterns ?? [];
  const defaultDeniedPatterns = policy?.defaultDeniedPathPatterns ?? [];

  const isDirty =
    builtinDraft !== null || customRulesDraft !== null || deniedPatternsDraft !== null;

  function handleBuiltinChange(key: keyof BuiltinToolDefaultsDto, value: BuiltinToolPolicyAction) {
    setBuiltinDraft({
      ...builtinDefaults,
      [key]: value,
    });
    setFeedback(null);
    setSaveError(null);
  }

  function handleRuleEffectChange(nextEffect: PolicyEffectKind) {
    setRuleDraft((prev) => {
      if (!prev) return null;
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
    });
    setRuleError(null);
  }

  function handleRuleToolChange(nextTool: string) {
    setRuleDraft((prev) => {
      if (!prev) return null;
      return {
        ...prev,
        toolName: nextTool,
        commandPattern: nextTool === "terminal_exec" ? prev.commandPattern : "",
      };
    });
    setRuleError(null);
  }

  function handleApplyRuleDraft() {
    if (!ruleDraft) return;
    const id = ruleDraft.id.trim();
    const reason = ruleDraft.reason.trim();
    const toolName = ruleDraft.toolName.trim();
    const pathPattern = ruleDraft.pathPattern.trim();
    const commandPattern = ruleDraft.commandPattern.trim();

    if (!id) {
      setRuleError("规则 ID 不能为空");
      return;
    }
    if (!reason) {
      setRuleError("规则说明不能为空");
      return;
    }
    if (!toolName && !pathPattern && !commandPattern) {
      setRuleError("目标工具、路径模式与命令模式至少填写一项");
      return;
    }
    if (commandPattern && toolName !== "terminal_exec") {
      setRuleError("填写命令模式时目标工具必须选择 terminal_exec");
      return;
    }
    if (
      ruleDraft.effect === "allow" &&
      !CONTROLLED_TOOL_OPTIONS.some((opt) => opt.value === toolName)
    ) {
      setRuleError("允许规则必须精确指定 5 个内置受控工具之一");
      return;
    }

    const nextRule: CustomPolicyRuleDto = {
      id,
      effect: ruleDraft.effect,
      ...(ruleDraft.effect === "ask" ? { riskLevel: ruleDraft.riskLevel } : {}),
      ...(toolName ? { toolName } : {}),
      workspaceBoundary: ruleDraft.workspaceBoundary,
      ...(pathPattern ? { pathPattern } : {}),
      ...(commandPattern ? { commandPattern } : {}),
      reason,
    };

    const nextList = [...customRules];
    if (ruleDraft.editingIndex !== null) {
      nextList[ruleDraft.editingIndex] = nextRule;
    } else {
      nextList.push(nextRule);
    }

    setCustomRulesDraft(nextList);
    setRuleDraft(null);
    setRuleError(null);
    setFeedback(null);
    setSaveError(null);
  }

  function handleDeleteRule(index: number) {
    const nextList = customRules.filter((_, idx) => idx !== index);
    setCustomRulesDraft(nextList);
    if (ruleDraft && ruleDraft.editingIndex !== null) {
      if (ruleDraft.editingIndex === index) {
        setRuleDraft(null);
        setRuleError(null);
      } else if (index < ruleDraft.editingIndex) {
        setRuleDraft((prev) =>
          prev && prev.editingIndex !== null
            ? { ...prev, editingIndex: prev.editingIndex - 1 }
            : prev,
        );
      }
    }
    setFeedback(null);
    setSaveError(null);
  }

  function handleAddDeniedPattern() {
    const trimmed = newDeniedPattern.trim();
    if (!trimmed) return;
    if (!deniedPatterns.includes(trimmed)) {
      setDeniedPatternsDraft([...deniedPatterns, trimmed]);
    }
    setNewDeniedPattern("");
    setFeedback(null);
    setSaveError(null);
  }

  function handleRemoveDeniedPattern(pattern: string) {
    setDeniedPatternsDraft(deniedPatterns.filter((item) => item !== pattern));
    setFeedback(null);
    setSaveError(null);
  }

  function handleResetDeniedPatterns() {
    if (defaultDeniedPatterns.length === 0) return;
    setDeniedPatternsDraft([...defaultDeniedPatterns]);
    setFeedback(null);
    setSaveError(null);
  }

  function handleRuleFormSubmit(event: FormEvent<HTMLFormElement>) {
    event.preventDefault();
    handleApplyRuleDraft();
  }

  async function handleSubmitPolicy() {
    if (!policyReady || saving) return;

    setSaving(true);
    setSaveError(null);
    setFeedback(null);

    try {
      await onSavePolicy({
        builtinDefaults,
        customRules,
        deniedPathPatterns: deniedPatterns,
      });
      setBuiltinDraft(null);
      setCustomRulesDraft(null);
      setDeniedPatternsDraft(null);
      setRuleDraft(null);
      setFeedback("安全策略已持久化保存，既有会话临时始终允许授权已清空");
    } catch (error) {
      setSaveError(normalizeIpcError(error));
    } finally {
      setSaving(false);
    }
  }

  const isSearching = tokenizeQuery(searchQuery).length > 0;
  const builtinGroupHit = !isSearching || matchSettingsQuery(searchQuery, SECURITY_BUILTIN_KEYWORDS);
  const matchingBuiltinRows = isSearching
    ? BUILTIN_TOOL_ROWS.filter((row) =>
        matchSettingsQuery(searchQuery, row.label, row.description, row.toolName),
      )
    : BUILTIN_TOOL_ROWS;
  const showBaselineRow =
    !isSearching ||
    matchSettingsQuery(searchQuery, SECURITY_BASELINE_KEYWORDS) ||
    matchingBuiltinRows.length === 0;
  const visibleBuiltinRows =
    !isSearching || matchingBuiltinRows.length === 0 ? BUILTIN_TOOL_ROWS : matchingBuiltinRows;

  const customRulesGroupHit =
    !isSearching ||
    matchSettingsQuery(searchQuery, SECURITY_CUSTOM_RULES_KEYWORDS) ||
    customRules.some((rule) =>
      matchSettingsQuery(
        searchQuery,
        rule.id,
        rule.effect,
        rule.toolName,
        rule.pathPattern,
        rule.commandPattern,
        rule.reason,
      ),
    );

  const deniedPathsGroupHit =
    !isSearching ||
    matchSettingsQuery(searchQuery, SECURITY_DENIED_PATHS_KEYWORDS) ||
    deniedPatterns.some((pattern) => matchSettingsQuery(searchQuery, pattern));

  const ruleToolOptions: SelectOption<string>[] =
    ruleDraft?.effect === "allow"
      ? [...CONTROLLED_TOOL_OPTIONS]
      : [{ value: "", label: "全部工具" }, ...CONTROLLED_TOOL_OPTIONS];

  const ruleBoundaryOptions: SelectOption<WorkspaceBoundary>[] =
    ruleDraft?.effect === "allow"
      ? [
          { value: "inside_workspace", label: "仅工作区内" },
          { value: "any", label: "任意位置" },
        ]
      : [
          { value: "inside_workspace", label: "仅工作区内" },
          { value: "outside_workspace", label: "仅工作区外" },
          { value: "any", label: "任意位置" },
        ];

  return (
    <div className="space-y-4">
      {builtinGroupHit && (
        <SettingsGroup title="默认工具权限">
          {!isDesktop && (
            <div className="px-4 py-3 text-ui text-fg-secondary" role="status">
              浏览器预览模式下不可读取或保存本地安全策略
            </div>
          )}
          {isDesktop && policyLoading && policy === null && (
            <div className="px-4 py-3 text-ui text-fg-secondary" role="status">
              正在读取持久化安全策略
            </div>
          )}

          {visibleBuiltinRows.map((row) => (
            <SettingsRow
              key={row.key}
              label={row.label}
              description={row.description}
              control={(ids) => (
                <Select
                  {...ids}
                  value={builtinDefaults[row.key]}
                  options={BUILTIN_POLICY_OPTIONS}
                  disabled={!policyReady || saving}
                  onValueChange={(value) => handleBuiltinChange(row.key, value)}
                />
              )}
            />
          ))}

          {showBaselineRow && (
            <SettingsRow
              kind="action"
              label="高危命令拒绝基线"
              description="内置拦截根目录递归删除、磁盘格式化、远程脚本管道执行、提权与编码混淆命令，不可通过配置关闭"
              control={() => (
                <span className="inline-flex shrink-0 items-center gap-1.5 text-meta font-medium text-fg-secondary">
                  <Shield size={14} strokeWidth={1.6} aria-hidden />
                  <span>强制开启</span>
                </span>
              )}
            />
          )}
        </SettingsGroup>
      )}

      {customRulesGroupHit && (
        <SettingsGroup title="自定义审批规则">
          {customRules.length === 0 ? (
            <div className="px-4 py-3 text-ui text-fg-secondary">
              暂无自定义规则。规则按拒绝优先于询问、询问优先于允许合并；显式自定义询问规则不会被会话“始终允许”覆盖。
            </div>
          ) : (
            customRules.map((rule, index) => (
              <SettingsRow
                key={`${rule.id}-${index}`}
                kind="action"
                label={rule.id}
                description={summarizeRule(rule)}
                control={(ids) => (
                  <div className="flex shrink-0 items-center gap-1">
                    <Button
                      {...ids}
                      variant="plain"
                      aria-label={
                        ruleDraft?.editingIndex === index
                          ? `收起规则 ${rule.id}`
                          : `编辑规则 ${rule.id}`
                      }
                      title={ruleDraft?.editingIndex === index ? "收起编辑" : "编辑规则"}
                      className="size-7"
                      disabled={!policyReady || saving}
                      onClick={() => {
                        setRuleError(null);
                        setRuleDraft(
                          ruleDraft?.editingIndex === index
                            ? null
                            : createDraftFromRule(rule, index),
                        );
                      }}
                    >
                      {ruleDraft?.editingIndex === index ? (
                        <ChevronUp size={14} strokeWidth={1.6} aria-hidden />
                      ) : (
                        <Pencil size={14} strokeWidth={1.6} aria-hidden />
                      )}
                    </Button>
                    <Button
                      variant="plain"
                      aria-label={`删除规则 ${rule.id}`}
                      title="删除规则"
                      className="size-7 text-fg-secondary hover:text-danger"
                      disabled={!policyReady || saving}
                      onClick={() => handleDeleteRule(index)}
                    >
                      <Trash2 size={14} strokeWidth={1.6} aria-hidden />
                    </Button>
                  </div>
                )}
              />
            ))
          )}

          <SettingsRow
            kind="action"
            label="新增自定义规则"
            description="允许规则须绑定 5 个受控内置工具之一且不可放行工作区外；命令模式仅限 terminal_exec"
            control={(ids) => (
              <Button
                {...ids}
                variant="outline"
                className="h-8 gap-1.5 px-3"
                disabled={!policyReady || saving}
                onClick={() => {
                  setRuleError(null);
                  setRuleDraft(createNewRuleDraft(customRules));
                }}
              >
                <Plus size={14} strokeWidth={1.6} aria-hidden />
                <span>新增规则</span>
              </Button>
            )}
          />
        </SettingsGroup>
      )}

      {customRulesGroupHit && ruleDraft && (
        <form noValidate onSubmit={handleRuleFormSubmit}>
          <SettingsGroup title={ruleDraft.editingIndex === null ? "填写规则参数" : `编辑规则：${ruleDraft.id}`}>
          <SettingsRow
            label="规则 ID"
            description="仅允许 ASCII 字母、数字、下划线、冒号与连字符，禁 default-/baseline- 前缀"
            control={(ids) => (
              <input
                {...ids}
                type="text"
                value={ruleDraft.id}
                disabled={saving}
                onChange={(event) => {
                  const value = event.target.value;
                  setRuleDraft((prev) => (prev ? { ...prev, id: value } : null));
                  setRuleError(null);
                }}
                placeholder="例如：rule-git-status"
                className={FIELD_CLASS}
              />
            )}
          />

          <SettingsRow
            label="策略动作"
            description="优先级：拒绝 > 询问 > 允许"
            control={(ids) => (
              <Select
                {...ids}
                value={ruleDraft.effect}
                options={POLICY_EFFECT_OPTIONS}
                disabled={saving}
                onValueChange={handleRuleEffectChange}
              />
            )}
          />

          {ruleDraft.effect === "ask" && (
            <SettingsRow
              label="风险级别"
              description="高风险审批卡在流内不显示“始终允许”按钮"
              control={(ids) => (
                <Select
                  {...ids}
                  value={ruleDraft.riskLevel}
                  options={RISK_LEVEL_OPTIONS}
                  disabled={saving}
                  onValueChange={(value) => {
                    setRuleDraft((prev) => (prev ? { ...prev, riskLevel: value } : null));
                  }}
                />
              )}
            />
          )}

          <SettingsRow
            label="目标工具"
            description={
              ruleDraft.effect === "allow"
                ? "允许规则必须精确指定单个受控内置工具"
                : "留空表示匹配全部受控工具（支持按路径跨工具拦截）"
            }
            control={(ids) => (
              <Select
                {...ids}
                value={ruleDraft.toolName}
                options={ruleToolOptions}
                disabled={saving}
                onValueChange={handleRuleToolChange}
              />
            )}
          />

          <SettingsRow
            label="工作区边界"
            description="限定规则仅在工作区内、工作区外或任意位置生效"
            control={(ids) => (
              <Select
                {...ids}
                value={ruleDraft.workspaceBoundary}
                options={ruleBoundaryOptions}
                disabled={saving}
                onValueChange={(value) => {
                  setRuleDraft((prev) => (prev ? { ...prev, workspaceBoundary: value } : null));
                }}
              />
            )}
          />

          <SettingsRow
            label="路径模式（可选）"
            description="支持通配符与空格（如 My Docs/**、**/*.secret）"
            control={(ids) => (
              <input
                {...ids}
                type="text"
                value={ruleDraft.pathPattern}
                disabled={saving}
                onChange={(event) => {
                  const value = event.target.value;
                  setRuleDraft((prev) => (prev ? { ...prev, pathPattern: value } : null));
                  setRuleError(null);
                }}
                placeholder="例如：docs/**"
                className={FIELD_CLASS}
              />
            )}
          />

          {ruleDraft.toolName === "terminal_exec" && (
            <SettingsRow
              label="命令模式（可选）"
              description="仅限 terminal_exec，支持空格与通配（如 git status*）"
              control={(ids) => (
                <input
                  {...ids}
                  type="text"
                  value={ruleDraft.commandPattern}
                  disabled={saving}
                  onChange={(event) => {
                    const value = event.target.value;
                    setRuleDraft((prev) => (prev ? { ...prev, commandPattern: value } : null));
                    setRuleError(null);
                  }}
                  placeholder="例如：git status*"
                  className={FIELD_CLASS}
                />
              )}
            />
          )}

          <SettingsRow
            label="规则说明"
            description="触发审批或拒绝时展示给用户的具体原因"
            control={(ids) => (
              <input
                {...ids}
                type="text"
                value={ruleDraft.reason}
                disabled={saving}
                onChange={(event) => {
                  const value = event.target.value;
                  setRuleDraft((prev) => (prev ? { ...prev, reason: value } : null));
                  setRuleError(null);
                }}
                placeholder="例如：修改文档前需人工确认"
                className={FIELD_CLASS}
              />
            )}
          />

          {ruleError && (
            <div role="alert" className="mx-4 my-2 rounded-sm bg-danger-soft px-3 py-2 text-ui text-danger">
              {ruleError}
            </div>
          )}

          <div className="flex items-center justify-end gap-2 px-4 py-2.5">
            <Button
              variant="outline"
              className="h-7 px-3"
              disabled={saving}
              onClick={() => {
                setRuleDraft(null);
                setRuleError(null);
              }}
            >
              取消
            </Button>
            <Button
              type="submit"
              variant="outline"
              className="h-7 px-3"
              disabled={saving}
            >
              应用规则
            </Button>
          </div>
        </SettingsGroup>
        </form>
      )}

      {deniedPathsGroupHit && (
        <SettingsGroup title="敏感路径禁用模式">
          <SettingsRow
            label="新增禁用路径"
            description="同步下发至文件沙箱、受控终端与策略引擎三层拦截"
            control={(ids) => (
              <div className="flex items-center gap-1.5">
                <input
                  {...ids}
                  type="text"
                  value={newDeniedPattern}
                  disabled={!policyReady || saving}
                  onChange={(event) => setNewDeniedPattern(event.target.value)}
                  onKeyDown={(event) => {
                    if (event.key === "Enter") {
                      event.preventDefault();
                      handleAddDeniedPattern();
                    }
                  }}
                  placeholder="例如：**/*.secret"
                  className="h-8 w-44 rounded-sm border border-border-strong bg-surface-canvas px-2.5 font-mono text-meta text-fg placeholder:text-fg-tertiary focus-visible:ring-2 focus-visible:ring-accent focus-visible:outline-none disabled:pointer-events-none disabled:opacity-50"
                />
                <Button
                  variant="outline"
                  className="h-8 px-3"
                  disabled={!policyReady || saving || newDeniedPattern.trim() === ""}
                  onClick={handleAddDeniedPattern}
                >
                  添加
                </Button>
              </div>
            )}
          />

          <div className="space-y-2 px-4 py-3">
            <div className="flex items-center justify-between gap-2">
              <span className="text-ui text-fg">当前禁用模式（{deniedPatterns.length}）</span>
              <Button
                variant="plain"
                className="h-7 gap-1 px-2 text-meta"
                disabled={!policyReady || saving || defaultDeniedPatterns.length === 0}
                onClick={handleResetDeniedPatterns}
              >
                <RotateCcw size={13} strokeWidth={1.6} aria-hidden />
                <span>恢复默认</span>
              </Button>
            </div>

            {deniedPatterns.length === 0 ? (
              <p className="text-meta text-fg-secondary">当前未配置敏感路径禁用模式。</p>
            ) : (
              <ul
                aria-label="禁用路径列表"
                className="max-h-[180px] divide-y divide-hairline overflow-y-auto rounded-sm bg-surface-canvas"
              >
                {deniedPatterns.map((pattern) => (
                  <li
                    key={pattern}
                    className="flex items-center justify-between gap-2 px-3 py-1.5"
                  >
                    <span className="truncate font-mono text-meta text-fg">{pattern}</span>
                    <Button
                      variant="plain"
                      aria-label={`移除禁用路径 ${pattern}`}
                      title="移除禁用路径"
                      className="size-6 rounded-xs text-fg-secondary hover:text-danger"
                      disabled={!policyReady || saving}
                      onClick={() => handleRemoveDeniedPattern(pattern)}
                    >
                      <X size={13} strokeWidth={1.6} aria-hidden />
                    </Button>
                  </li>
                ))}
              </ul>
            )}
          </div>
        </SettingsGroup>
      )}

      {isDesktop && policyError && policy === null && (
        <div role="alert" className="rounded-sm bg-danger-soft px-3 py-2 text-ui text-danger">
          无法读取安全策略：{policyError.message}
        </div>
      )}

      {saveError && (
        <div role="alert" className="rounded-sm bg-danger-soft px-3 py-2 text-ui text-danger">
          {saveError.message}
        </div>
      )}

      <div className="flex items-center justify-between gap-3 px-1">
        <div className="min-w-0 flex-1">
          {feedback ? (
            <p role="status" className="text-ui text-fg-secondary">
              {feedback}
            </p>
          ) : isDirty ? (
            <p role="status" className="text-ui text-fg-secondary">
              安全策略有未保存更改；保存后将立即作用于后续对话并清空既有会话临时授权
            </p>
          ) : null}
        </div>
        <Button
          variant="ink"
          className="h-8 px-4"
          disabled={!policyReady || saving}
          onClick={() => void handleSubmitPolicy()}
        >
          {saving ? "保存中..." : "保存安全策略"}
        </Button>
      </div>
    </div>
  );
}
