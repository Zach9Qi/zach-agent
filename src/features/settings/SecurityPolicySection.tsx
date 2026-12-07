import { Pencil, Plus, Shield, Trash2 } from "lucide-react";
import { useState } from "react";

import { Button } from "@/lib/ui/button";
import { Select } from "@/lib/ui/select";
import { SettingsGroup, SettingsRow } from "@/lib/ui/settings-group";
import { normalizeIpcError } from "@/services/chat";
import type { IpcError } from "@/types/ipc-common";
import type {
  BuiltinToolDefaultsDto,
  BuiltinToolPolicyAction,
  CustomPolicyRuleDto,
  SaveSecurityPolicyInput,
  SecurityPolicyDto,
} from "@/types/ipc-policy";

import {
  BUILTIN_POLICY_OPTIONS,
  BUILTIN_TOOL_ROWS,
  createDraftFromRule,
  createNewRuleDraft,
  DEFAULT_BUILTIN_DEFAULTS,
  summarizeRule,
  type RuleDraft,
} from "./security-policy-draft";
import { SecurityDeniedPathsGroup } from "./SecurityDeniedPathsGroup";
import { SecurityRuleDialog } from "./SecurityRuleDialog";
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
  const [ruleDraftTarget, setRuleDraftTarget] = useState<RuleDraft | null>(null);
  const [saving, setSaving] = useState(false);
  const [saveError, setSaveError] = useState<IpcError | null>(null);
  const [feedback, setFeedback] = useState<string | null>(null);

  const policyReady = isDesktop && policy !== null;
  const builtinDefaults: BuiltinToolDefaultsDto =
    builtinDraft ?? policy?.builtinDefaults ?? DEFAULT_BUILTIN_DEFAULTS;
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

  function handleApplyRule(nextRule: CustomPolicyRuleDto) {
    const editingIndex = ruleDraftTarget?.editingIndex ?? null;
    const nextList = [...customRules];
    if (editingIndex !== null) {
      nextList[editingIndex] = nextRule;
    } else {
      nextList.push(nextRule);
    }
    setCustomRulesDraft(nextList);
    setRuleDraftTarget(null);
    setFeedback(null);
    setSaveError(null);
  }

  function handleDeleteRule(index: number) {
    const nextList = customRules.filter((_, idx) => idx !== index);
    setCustomRulesDraft(nextList);
    if (ruleDraftTarget && ruleDraftTarget.editingIndex !== null) {
      if (ruleDraftTarget.editingIndex === index) {
        setRuleDraftTarget(null);
      } else if (index < ruleDraftTarget.editingIndex) {
        setRuleDraftTarget((prev) =>
          prev && prev.editingIndex !== null
            ? { ...prev, editingIndex: prev.editingIndex - 1 }
            : prev,
        );
      }
    }
    setFeedback(null);
    setSaveError(null);
  }

  function handleAddDeniedPattern(pattern: string) {
    if (!deniedPatterns.includes(pattern)) {
      setDeniedPatternsDraft([...deniedPatterns, pattern]);
    }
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
      setRuleDraftTarget(null);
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
                      aria-label={`编辑规则 ${rule.id}`}
                      title="编辑规则"
                      className="size-7"
                      disabled={!policyReady || saving}
                      onClick={() => setRuleDraftTarget(createDraftFromRule(rule, index))}
                    >
                      <Pencil size={14} strokeWidth={1.6} aria-hidden />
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
                onClick={() => setRuleDraftTarget(createNewRuleDraft(customRules))}
              >
                <Plus size={14} strokeWidth={1.6} aria-hidden />
                <span>新增规则</span>
              </Button>
            )}
          />
        </SettingsGroup>
      )}

      {deniedPathsGroupHit && (
        <SecurityDeniedPathsGroup
          patterns={deniedPatterns}
          defaultPatterns={defaultDeniedPatterns}
          disabled={!policyReady || saving}
          onAddPattern={handleAddDeniedPattern}
          onRemovePattern={handleRemoveDeniedPattern}
          onResetPatterns={handleResetDeniedPatterns}
        />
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

      {ruleDraftTarget && (
        <SecurityRuleDialog
          key={
            ruleDraftTarget.editingIndex === null
              ? `new:${ruleDraftTarget.id}`
              : `edit:${ruleDraftTarget.id}`
          }
          initialDraft={ruleDraftTarget}
          saving={saving}
          onClose={() => setRuleDraftTarget(null)}
          onApply={handleApplyRule}
        />
      )}
    </div>
  );
}
