import {
  ChevronRight,
  FilePen,
  FilePlus2,
  FileText,
  FolderOpen,
  Pencil,
  Plus,
  Shield,
  Terminal,
  Trash2,
} from "lucide-react";
import { useEffect, useId, useRef, useState } from "react";

import { cn } from "@/lib/cn";
import { Button } from "@/lib/ui/button";
import { Collapse } from "@/lib/ui/collapse";
import { SegmentedControl } from "@/lib/ui/segmented-control";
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
  BOUNDARY_LABELS,
  BUILTIN_POLICY_OPTIONS,
  BUILTIN_TOOL_ROWS,
  createDraftFromRule,
  createNewRuleDraft,
  DEFAULT_BUILTIN_DEFAULTS,
  EFFECT_LABELS,
  formatToolDisplayName,
  RISK_LABELS,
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

const TOOL_ICON_PROPS = { size: 16, strokeWidth: 1.6, "aria-hidden": true } as const;

function BuiltinToolIcon({ toolKey }: { toolKey: keyof BuiltinToolDefaultsDto }) {
  switch (toolKey) {
    case "fileRead":
      return <FileText {...TOOL_ICON_PROPS} />;
    case "fileList":
      return <FolderOpen {...TOOL_ICON_PROPS} />;
    case "fileWrite":
      return <FilePlus2 {...TOOL_ICON_PROPS} />;
    case "fileEdit":
      return <FilePen {...TOOL_ICON_PROPS} />;
    case "terminalExec":
      return <Terminal {...TOOL_ICON_PROPS} />;
  }
}

function effectToneClass(rule: CustomPolicyRuleDto): string {
  if (rule.effect === "deny") return "text-danger";
  if (rule.effect === "ask" && rule.riskLevel === "high") return "text-warning";
  return "text-fg";
}

export function SecurityPolicySection({
  isDesktop,
  policy,
  policyLoading,
  policyError,
  searchQuery = "",
  onSavePolicy,
}: SecurityPolicySectionProps) {
  const [optimisticPolicy, setOptimisticPolicy] = useState<SaveSecurityPolicyInput | null>(null);
  const [ruleDraftTarget, setRuleDraftTarget] = useState<RuleDraft | null>(null);
  const [baselineOpen, setBaselineOpen] = useState(false);
  const [saving, setSaving] = useState(false);
  const [saveError, setSaveError] = useState<IpcError | null>(null);
  const [feedback, setFeedback] = useState<string | null>(null);

  const baselineDetailId = useId();
  const mountedRef = useRef(true);
  const flushingRef = useRef(false);
  const flushPromiseRef = useRef<Promise<void>>(Promise.resolve());
  const pendingNextRef = useRef<SaveSecurityPolicyInput | null>(null);
  const latestDraftRef = useRef<SaveSecurityPolicyInput | null>(null);
  const persistedPolicyRef = useRef<SecurityPolicyDto | null>(policy);
  const onSavePolicyRef = useRef(onSavePolicy);

  useEffect(() => {
    onSavePolicyRef.current = onSavePolicy;
    persistedPolicyRef.current = policy;
  });

  useEffect(() => {
    mountedRef.current = true;
    return () => {
      mountedRef.current = false;
    };
  }, []);

  const policyReady = isDesktop && policy !== null;
  const builtinDefaults: BuiltinToolDefaultsDto =
    optimisticPolicy?.builtinDefaults ?? policy?.builtinDefaults ?? DEFAULT_BUILTIN_DEFAULTS;
  const customRules = optimisticPolicy?.customRules ?? policy?.customRules ?? [];
  const deniedPatterns = optimisticPolicy?.deniedPathPatterns ?? policy?.deniedPathPatterns ?? [];
  const defaultDeniedPatterns = policy?.defaultDeniedPathPatterns ?? [];

  function snapshotPolicy(): SaveSecurityPolicyInput {
    const source = latestDraftRef.current ?? persistedPolicyRef.current;
    return {
      builtinDefaults: { ...(source?.builtinDefaults ?? DEFAULT_BUILTIN_DEFAULTS) },
      customRules: [...(source?.customRules ?? [])],
      deniedPathPatterns: [...(source?.deniedPathPatterns ?? [])],
    };
  }

  // 自动即时保存队列：快速连续点击时仅保持单条在途请求并按最新快照串行落盘；
  // 失败且无后续排队改动时自动回滚乐观态至服务端持久化快照。
  function enqueueAutoSave(nextInput: SaveSecurityPolicyInput) {
    if (!policyReady) return;
    latestDraftRef.current = nextInput;
    setOptimisticPolicy(nextInput);
    setSaveError(null);
    setFeedback(null);
    pendingNextRef.current = nextInput;

    if (flushingRef.current) return;

    flushingRef.current = true;
    setSaving(true);
    const runFlush = (async () => {
      try {
        while (pendingNextRef.current !== null) {
          const payload = pendingNextRef.current;
          pendingNextRef.current = null;
          try {
            await onSavePolicyRef.current(payload);
            if (!mountedRef.current) return;
            if (persistedPolicyRef.current) {
              persistedPolicyRef.current = { ...persistedPolicyRef.current, ...payload };
            }
            if (pendingNextRef.current === null) {
              latestDraftRef.current = null;
              setOptimisticPolicy(null);
              setSaveError(null);
              setFeedback("已保存");
            }
          } catch (error) {
            if (!mountedRef.current) return;
            if (pendingNextRef.current === null) {
              latestDraftRef.current = null;
              setOptimisticPolicy(null);
              setRuleDraftTarget((prev) => (prev && prev.editingIndex !== null ? null : prev));
              setSaveError(normalizeIpcError(error));
              setFeedback(null);
            }
          }
        }
      } finally {
        flushingRef.current = false;
        if (mountedRef.current) {
          setSaving(false);
        }
      }
    })();
    flushPromiseRef.current = runFlush;
  }

  function handleBuiltinChange(key: keyof BuiltinToolDefaultsDto, value: BuiltinToolPolicyAction) {
    const current = snapshotPolicy();
    enqueueAutoSave({
      ...current,
      builtinDefaults: {
        ...current.builtinDefaults,
        [key]: value,
      },
    });
  }

  async function handleApplyRule(nextRule: CustomPolicyRuleDto): Promise<void> {
    if (!policyReady) return;
    await flushPromiseRef.current;
    if (!mountedRef.current) return;

    const editingIndex = ruleDraftTarget?.editingIndex ?? null;
    const base = snapshotPolicy();
    const nextList = [...base.customRules];
    if (editingIndex !== null && editingIndex < nextList.length) {
      nextList[editingIndex] = nextRule;
    } else {
      nextList.push(nextRule);
    }
    const payload: SaveSecurityPolicyInput = {
      ...base,
      customRules: nextList,
    };

    setSaving(true);
    setSaveError(null);
    setFeedback(null);
    try {
      await onSavePolicyRef.current(payload);
      if (!mountedRef.current) return;
      if (persistedPolicyRef.current) {
        persistedPolicyRef.current = { ...persistedPolicyRef.current, ...payload };
      }
      latestDraftRef.current = null;
      setOptimisticPolicy(null);
      setRuleDraftTarget(null);
      setFeedback("已保存");
    } catch (error) {
      throw normalizeIpcError(error);
    } finally {
      if (mountedRef.current) {
        setSaving(false);
      }
    }
  }

  function handleDeleteRule(index: number) {
    const current = snapshotPolicy();
    const nextList = current.customRules.filter((_, idx) => idx !== index);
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
    enqueueAutoSave({
      ...current,
      customRules: nextList,
    });
  }

  function handleAddDeniedPattern(pattern: string) {
    const current = snapshotPolicy();
    if (current.deniedPathPatterns.includes(pattern)) return;
    enqueueAutoSave({
      ...current,
      deniedPathPatterns: [...current.deniedPathPatterns, pattern],
    });
  }

  function handleRemoveDeniedPattern(pattern: string) {
    const current = snapshotPolicy();
    enqueueAutoSave({
      ...current,
      deniedPathPatterns: current.deniedPathPatterns.filter((item) => item !== pattern),
    });
  }

  function handleResetDeniedPatterns() {
    if (defaultDeniedPatterns.length === 0) return;
    const current = snapshotPolicy();
    enqueueAutoSave({
      ...current,
      deniedPathPatterns: [...defaultDeniedPatterns],
    });
  }

  const isSearching = tokenizeQuery(searchQuery).length > 0;
  const builtinGroupHit = !isSearching || matchSettingsQuery(searchQuery, SECURITY_BUILTIN_KEYWORDS);
  const matchingBuiltinRows = isSearching
    ? BUILTIN_TOOL_ROWS.filter((row) =>
        matchSettingsQuery(searchQuery, row.label, row.toolName),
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

  const statusText = saving ? "保存中…" : feedback;
  const statusOnBuiltin = builtinGroupHit;
  const statusOnCustomRules = !builtinGroupHit && customRulesGroupHit;
  const statusOnDeniedPaths = !builtinGroupHit && !customRulesGroupHit && deniedPathsGroupHit;

  return (
    <div className="space-y-6">
      {builtinGroupHit && (
        <SettingsGroup
          title="工具权限"
          action={
            statusOnBuiltin && statusText ? (
              <span role="status" className="text-meta text-fg-secondary">
                {statusText}
              </span>
            ) : undefined
          }
        >
          {!isDesktop && (
            <div className="px-4 py-3 text-ui text-fg-secondary" role="status">
              桌面应用中可用
            </div>
          )}
          {isDesktop && policyLoading && policy === null && (
            <div className="px-4 py-3 text-ui text-fg-secondary" role="status">
              正在读取权限配置
            </div>
          )}

          {visibleBuiltinRows.map((row) => (
            <SettingsRow
              key={row.key}
              kind="action"
              label={row.label}
              icon={<BuiltinToolIcon toolKey={row.key} />}
              control={() => (
                <SegmentedControl
                  aria-label={row.label}
                  value={builtinDefaults[row.key]}
                  options={BUILTIN_POLICY_OPTIONS}
                  disabled={!policyReady}
                  onValueChange={(value) => handleBuiltinChange(row.key, value)}
                />
              )}
            />
          ))}

          {showBaselineRow && (
            <div>
              <button
                type="button"
                aria-expanded={baselineOpen}
                aria-controls={baselineDetailId}
                onClick={() => setBaselineOpen((prev) => !prev)}
                className="flex min-h-11 w-full items-center justify-between gap-3 px-4 py-2.5 text-left transition-colors duration-140 ease-apple last:rounded-b-md hover:bg-fill-hover focus-visible:ring-2 focus-visible:ring-accent focus-visible:outline-none"
              >
                <span className="flex min-w-0 items-center gap-2.5">
                  <Shield
                    size={16}
                    strokeWidth={1.6}
                    aria-hidden
                    className="shrink-0 text-fg-secondary"
                  />
                  <span className="truncate text-ui text-fg">高危终端命令拦截</span>
                </span>
                <span className="inline-flex shrink-0 items-center gap-1.5 text-meta text-fg-secondary">
                  <span>始终开启</span>
                  <ChevronRight
                    size={14}
                    strokeWidth={1.6}
                    aria-hidden
                    className={cn(
                      "transition-transform duration-180 ease-apple",
                      baselineOpen && "rotate-90",
                    )}
                  />
                </span>
              </button>
              <Collapse open={baselineOpen} id={baselineDetailId}>
                <div className="px-4 pb-3 pl-[42px] text-meta text-fg-secondary">
                  自动拦截根目录递归删除、磁盘格式化、远程脚本管道执行、提权与编码混淆命令。
                </div>
              </Collapse>
            </div>
          )}
        </SettingsGroup>
      )}

      {customRulesGroupHit && (
        <SettingsGroup
          title="自定义规则"
          action={
            <div className="flex items-center gap-2">
              {statusOnCustomRules && statusText && (
                <span role="status" className="text-meta text-fg-secondary">
                  {statusText}
                </span>
              )}
              <Button
                variant="plain"
                size="sm"
                className="px-2"
                disabled={!policyReady || saving}
                onClick={() => setRuleDraftTarget(createNewRuleDraft(customRules))}
              >
                <Plus size={13} strokeWidth={1.6} aria-hidden />
                <span>添加规则</span>
              </Button>
            </div>
          }
        >
          {customRules.length === 0 ? (
            <div className="px-4 py-3 text-ui text-fg-secondary">暂无自定义规则</div>
          ) : (
            customRules.map((rule, index) => {
              const effectBadge =
                rule.effect === "ask" && rule.riskLevel
                  ? `${EFFECT_LABELS[rule.effect]} · ${RISK_LABELS[rule.riskLevel]}`
                  : EFFECT_LABELS[rule.effect];
              const matchers = [rule.pathPattern, rule.commandPattern].filter(Boolean).join(" · ");

              return (
                <div
                  key={`${rule.id}-${index}`}
                  data-settings-row
                  className="flex min-h-11 items-center justify-between gap-4 px-4 py-2.5"
                >
                  <div className="min-w-0 flex-1 space-y-0.5">
                    <div className="flex flex-wrap items-center gap-x-2 gap-y-0.5">
                      <span className={cn("text-meta font-medium", effectToneClass(rule))}>
                        {effectBadge}
                      </span>
                      <span className="text-ui font-medium break-words text-fg">{rule.id}</span>
                      <span className="text-meta text-fg-secondary">
                        {formatToolDisplayName(rule.toolName)} ·{" "}
                        {BOUNDARY_LABELS[rule.workspaceBoundary]}
                      </span>
                    </div>
                    {(matchers || rule.reason) && (
                      <div className="flex flex-wrap items-center gap-x-2 gap-y-0.5 text-meta text-fg-secondary">
                        {matchers && <span className="font-mono break-all text-fg">{matchers}</span>}
                        {rule.reason && <span className="break-words">{rule.reason}</span>}
                      </div>
                    )}
                  </div>
                  <div className="flex shrink-0 items-center gap-1">
                    <Button
                      variant="plain"
                      size="icon-md"
                      aria-label={`编辑规则 ${rule.id}`}
                      title="编辑规则"
                      disabled={!policyReady || saving}
                      onClick={() => setRuleDraftTarget(createDraftFromRule(rule, index))}
                    >
                      <Pencil size={14} strokeWidth={1.6} aria-hidden />
                    </Button>
                    <Button
                      variant="plain"
                      size="icon-md"
                      aria-label={`删除规则 ${rule.id}`}
                      title="删除规则"
                      className="text-fg-secondary hover:text-danger"
                      disabled={!policyReady || saving}
                      onClick={() => handleDeleteRule(index)}
                    >
                      <Trash2 size={14} strokeWidth={1.6} aria-hidden />
                    </Button>
                  </div>
                </div>
              );
            })
          )}
        </SettingsGroup>
      )}

      {deniedPathsGroupHit && (
        <SecurityDeniedPathsGroup
          patterns={deniedPatterns}
          defaultPatterns={defaultDeniedPatterns}
          disabled={!policyReady}
          statusText={statusOnDeniedPaths ? statusText : null}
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
