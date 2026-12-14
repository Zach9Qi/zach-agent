import { useState } from "react";
import Eye from "~icons/lucide/eye";
import FolderOpen from "~icons/lucide/folder-open";
import Plus from "~icons/lucide/plus";
import Trash2 from "~icons/lucide/trash-2";

import { Button } from "@/lib/ui/button";
import { Switch } from "@/lib/ui/switch";
import { SettingsGroup } from "@/shared/settings-group";
import type { RuleSummaryDto } from "@/types/ipc-prompts";

import { PromptAssetDeleteDialog, type PromptAssetDeleteTarget } from "./PromptAssetDeleteDialog";
import { PromptDiagnosticList } from "./PromptDiagnosticList";
import { partitionDiagnostics, splitRulesByScope } from "./prompt-asset-draft";
import { RuleEditDialog, type RuleDialogState } from "./RuleEditDialog";
import type { PromptAssetsController } from "./use-prompt-assets";

export interface RulesViewProps {
  controller: PromptAssetsController;
}

/** 设置页「指令与技能 -> 规则」子视图：全局规则即时启停与 CRUD、工作区只读规则及预算诊断。 */
export function RulesView({ controller }: RulesViewProps) {
  const { snapshot, pending, errors, clearError, saveAsset, deleteAsset, openDir } = controller;
  const [ruleDialog, setRuleDialog] = useState<RuleDialogState | null>(null);
  const [deleteTarget, setDeleteTarget] = useState<PromptAssetDeleteTarget | null>(null);
  const [deleteError, setDeleteError] = useState<string | null>(null);

  if (!snapshot) {
    return null;
  }

  const { rules, workspaceRoot, workspaceTrusted, diagnostics } = snapshot;
  const { globalRules, workspaceRules } = splitRulesByScope(rules);
  const { ruleDiagnostics } = partitionDiagnostics(diagnostics);

  const handleToggleRule = (rule: RuleSummaryDto, nextEnabled: boolean) => {
    void saveAsset({
      kind: "rule",
      id: rule.id,
      title: rule.title,
      description: rule.description,
      enabled: nextEnabled,
      paths: rule.paths,
      body: rule.body,
    });
  };

  const handleConfirmDelete = async () => {
    if (!deleteTarget) return;
    setDeleteError(null);
    const ok = await deleteAsset({ kind: "rule", id: deleteTarget.id, scope: "global" });
    if (ok) {
      setDeleteTarget(null);
    } else {
      setDeleteError("删除规则失败，请稍后重试。");
    }
  };

  return (
    <div className="space-y-6">
      <div className="space-y-2">
        <SettingsGroup
          title="全局规则"
          action={
            <div className="flex items-center gap-2">
              <Button
                type="button"
                variant="plain"
                size="md"
                onClick={() => void openDir("rules")}
              >
                <FolderOpen className="h-3.5 w-3.5" aria-hidden="true" />
                打开目录
              </Button>
              <Button
                type="button"
                variant="outline"
                size="md"
                onClick={() => {
                  clearError("rule");
                  setRuleDialog({ mode: "create" });
                }}
              >
                <Plus className="h-3.5 w-3.5" aria-hidden="true" />
                新建规则
              </Button>
            </div>
          }
        >
          {globalRules.length === 0 ? (
            <div className="px-4 py-4 text-ui text-fg-secondary">
              暂无全局规则。点击「新建规则」编写跨项目复用的工程规范（单条上限 8 KiB，全局合并上限 24 KiB）。
            </div>
          ) : (
            <ul aria-label="全局规则列表" className="divide-y divide-hairline">
              {globalRules.map((rule) => (
                <li key={rule.id} className="flex items-start justify-between gap-4 px-4 py-3">
                  <div className="min-w-0 flex-1 space-y-1">
                    <div className="flex flex-wrap items-center gap-2">
                      <span className="text-ui font-medium text-fg">{rule.title}</span>
                      <code className="font-mono text-meta text-fg-secondary">{rule.id}</code>
                      <span className="rounded-sm border border-hairline bg-surface-muted px-1.5 py-0.5 text-meta text-fg-secondary">
                        {rule.paths.length > 0 ? `路径限定 ${rule.paths.length} 项` : "全会话生效"}
                      </span>
                    </div>
                    <p className="text-meta text-fg-secondary">
                      {rule.description || "暂无规则说明"}
                    </p>
                    <p className="font-mono text-meta text-fg-secondary">{rule.sourcePath}</p>
                  </div>

                  <div className="flex shrink-0 items-center gap-2">
                    <Switch
                      checked={rule.enabled}
                      disabled={pending}
                      aria-label={`启用规则 ${rule.title}`}
                      onCheckedChange={(checked) => handleToggleRule(rule, checked)}
                    />
                    <Button
                      type="button"
                      variant="outline"
                      size="sm"
                      onClick={() => {
                        clearError("rule");
                        setRuleDialog({ mode: "edit", rule });
                      }}
                    >
                      编辑
                    </Button>
                    <Button
                      type="button"
                      variant="plain"
                      size="icon-md"
                      aria-label={`删除规则 ${rule.title}`}
                      onClick={() => {
                        clearError("rule");
                        setDeleteError(null);
                        setDeleteTarget({ kind: "rule", id: rule.id, label: rule.title });
                      }}
                    >
                      <Trash2 className="h-3.5 w-3.5 text-fg-tertiary" aria-hidden="true" />
                    </Button>
                  </div>
                </li>
              ))}
            </ul>
          )}
        </SettingsGroup>
        {errors.dir && (
          <div role="alert" className="rounded-sm bg-danger-soft px-3 py-2 text-ui text-danger">
            {errors.dir.message}
          </div>
        )}
        {errors.rule && !ruleDialog && !deleteTarget && (
          <div role="alert" className="rounded-sm bg-danger-soft px-3 py-2 text-ui text-danger">
            {errors.rule.message}
          </div>
        )}
      </div>

      <SettingsGroup title="工作区规则（只读）">
        {workspaceRoot && !workspaceTrusted ? (
          <div className="px-4 py-4 text-ui text-fg-secondary">
            当前工作区（<span className="font-mono text-meta">{workspaceRoot}</span>
            ）尚未受信任，已跳过加载仓库规则与外部指令；前往「安全与权限」信任该工作区后生效。
          </div>
        ) : workspaceRules.length === 0 ? (
          <div className="px-4 py-4 text-ui text-fg-secondary">
            {workspaceRoot
              ? "当前受信任工作区未发现工作区规则或 AGENTS.md / CLAUDE.md 文件。"
              : "未关联打开的工作区目录；打开并信任项目后将在此展示其只读规则（合并上限 32 KiB）。"}
          </div>
        ) : (
          <ul aria-label="工作区规则列表" className="divide-y divide-hairline">
            {workspaceRules.map((rule) => (
              <li
                key={`${rule.scope}-${rule.id}`}
                className="flex items-start justify-between gap-4 px-4 py-3"
              >
                <div className="min-w-0 flex-1 space-y-1">
                  <div className="flex flex-wrap items-center gap-2">
                    <span className="text-ui font-medium text-fg">{rule.title}</span>
                    <code className="font-mono text-meta text-fg-secondary">{rule.id}</code>
                    <span className="rounded-sm border border-hairline bg-surface-muted px-1.5 py-0.5 text-meta text-fg-secondary">
                      工作区只读
                    </span>
                    {!rule.enabled && (
                      <span className="rounded-sm border border-hairline bg-surface-muted px-1.5 py-0.5 text-meta text-fg-secondary">
                        已禁用
                      </span>
                    )}
                  </div>
                  <p className="text-meta text-fg-secondary">
                    {rule.description || "由工作区仓库文件提供"}
                  </p>
                  <p className="font-mono text-meta text-fg-secondary">{rule.sourcePath}</p>
                </div>

                <div className="flex shrink-0 items-center gap-1.5">
                  <Button
                    type="button"
                    variant="outline"
                    size="sm"
                    onClick={() => setRuleDialog({ mode: "readonly", rule })}
                  >
                    <Eye className="h-3.5 w-3.5" aria-hidden="true" />
                    查看
                  </Button>
                </div>
              </li>
            ))}
          </ul>
        )}
      </SettingsGroup>

      <PromptDiagnosticList diagnostics={ruleDiagnostics} ariaLabel="规则预算与解析诊断" />

      <RuleEditDialog
        state={ruleDialog}
        rules={rules}
        pending={pending}
        error={errors.rule}
        onClose={() => setRuleDialog(null)}
        onSave={saveAsset}
      />

      <PromptAssetDeleteDialog
        target={deleteTarget}
        pending={pending}
        errorMessage={deleteError ?? errors.rule?.message ?? null}
        onClose={() => {
          setDeleteError(null);
          setDeleteTarget(null);
        }}
        onConfirm={handleConfirmDelete}
      />
    </div>
  );
}
