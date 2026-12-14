import { useState } from "react";
import Eye from "~icons/lucide/eye";
import FolderOpen from "~icons/lucide/folder-open";
import Plus from "~icons/lucide/plus";
import Trash2 from "~icons/lucide/trash-2";

import { Button } from "@/lib/ui/button";
import { SettingsGroup } from "@/shared/settings-group";

import { PromptAssetDeleteDialog, type PromptAssetDeleteTarget } from "./PromptAssetDeleteDialog";
import { PromptDiagnosticList, WorkspaceScopeEmptyNotice } from "./PromptDiagnosticList";
import { partitionDiagnostics } from "./prompt-asset-draft";
import { splitTemplatesByScope } from "./template-skill-draft";
import { TemplateEditDialog, type TemplateDialogState } from "./TemplateEditDialog";
import type { PromptAssetsController } from "./use-prompt-assets";

export interface TemplatesViewProps {
  controller: PromptAssetsController;
}

/** 设置页「指令与技能 -> 快捷模板」子视图：全局快捷模板 CRUD 与工作区只读模板展示。 */
export function TemplatesView({ controller }: TemplatesViewProps) {
  const { snapshot, pending, errors, clearError, saveAsset, deleteAsset, openDir } = controller;
  const [templateDialog, setTemplateDialog] = useState<TemplateDialogState | null>(null);
  const [deleteTarget, setDeleteTarget] = useState<PromptAssetDeleteTarget | null>(null);

  if (!snapshot) {
    return null;
  }

  const { templates, workspaceRoot, workspaceTrusted, diagnostics } = snapshot;
  const { globalTemplates, workspaceTemplates } = splitTemplatesByScope(templates);
  const { templateDiagnostics } = partitionDiagnostics(diagnostics);

  const handleConfirmDelete = async () => {
    if (!deleteTarget) return;
    const ok = await deleteAsset({ kind: "template", id: deleteTarget.id, scope: "global" });
    if (ok) {
      setDeleteTarget(null);
    }
  };

  return (
    <div className="space-y-6">
      <div className="space-y-2">
        <SettingsGroup
          title="全局快捷模板"
          action={
            <div className="flex items-center gap-2">
              <Button
                type="button"
                variant="plain"
                size="md"
                onClick={() => void openDir("templates")}
              >
                <FolderOpen className="h-3.5 w-3.5" aria-hidden="true" />
                打开目录
              </Button>
              <Button
                type="button"
                variant="outline"
                size="md"
                onClick={() => {
                  clearError("template");
                  setTemplateDialog({ mode: "create" });
                }}
              >
                <Plus className="h-3.5 w-3.5" aria-hidden="true" />
                新建模板
              </Button>
            </div>
          }
        >
          {globalTemplates.length === 0 ? (
            <div className="px-4 py-4 text-ui text-fg-secondary">
              暂无全局快捷模板。点击「新建模板」配置 /斜杠触发词与单遍变量展开内容。
            </div>
          ) : (
            <ul aria-label="全局快捷模板列表" className="divide-y divide-hairline">
              {globalTemplates.map((template) => (
                <li
                  key={template.sourcePath}
                  className="flex items-start justify-between gap-4 px-4 py-3"
                >
                  <div className="min-w-0 flex-1 space-y-1">
                    <div className="flex flex-wrap items-center gap-2">
                      <span className="text-ui font-medium text-fg">{template.title}</span>
                      <code className="font-mono text-meta text-fg-secondary">/{template.id}</code>
                      {template.args.length > 0 && (
                        <span className="rounded-sm border border-hairline bg-surface-subtle px-1.5 py-0.5 text-meta text-fg-secondary">
                          参数：{template.args.map((a) => (a.required ? `${a.name}*` : a.name)).join("、")}
                        </span>
                      )}
                    </div>
                    <p className="text-meta text-fg-secondary">
                      {template.description || "暂无模板说明"}
                    </p>
                    <p className="break-all font-mono text-meta text-fg-secondary">
                      {template.sourcePath}
                    </p>
                  </div>

                  <div className="flex shrink-0 items-center gap-2">
                    <Button
                      type="button"
                      variant="outline"
                      size="sm"
                      onClick={() => {
                        clearError("template");
                        setTemplateDialog({ mode: "edit", template });
                      }}
                    >
                      编辑
                    </Button>
                    <Button
                      type="button"
                      variant="plain"
                      size="icon-md"
                      aria-label={`删除快捷模板 ${template.title}`}
                      onClick={() => {
                        clearError("template");
                        setDeleteTarget({
                          kind: "template",
                          id: template.id,
                          label: template.title,
                        });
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
        {errors.template && (!templateDialog || templateDialog.mode === "readonly") && !deleteTarget && (
          <div role="alert" className="rounded-sm bg-danger-soft px-3 py-2 text-ui text-danger">
            {errors.template.message}
          </div>
        )}
      </div>

      <SettingsGroup title="工作区快捷模板（只读）">
        {workspaceTemplates.length === 0 ? (
          <WorkspaceScopeEmptyNotice
            workspaceRoot={workspaceRoot}
            workspaceTrusted={workspaceTrusted}
            assetLabel="工作区快捷模板"
            trustedEmptyHint="当前受信任工作区未发现 .agents/templates/ 快捷模板。"
            unboundEmptyHint="未关联打开的工作区目录；打开并信任项目后将在此展示其只读快捷模板。"
          />
        ) : (
          <ul aria-label="工作区快捷模板列表" className="divide-y divide-hairline">
            {workspaceTemplates.map((template) => (
              <li
                key={`${template.scope}:${template.sourcePath}`}
                className="flex items-start justify-between gap-4 px-4 py-3"
              >
                <div className="min-w-0 flex-1 space-y-1">
                  <div className="flex flex-wrap items-center gap-2">
                    <span className="text-ui font-medium text-fg">{template.title}</span>
                    <code className="font-mono text-meta text-fg-secondary">/{template.id}</code>
                    <span className="rounded-sm border border-hairline bg-surface-subtle px-1.5 py-0.5 text-meta text-fg-secondary">
                      工作区只读
                    </span>
                    {template.args.length > 0 && (
                      <span className="rounded-sm border border-hairline bg-surface-subtle px-1.5 py-0.5 text-meta text-fg-secondary">
                        参数：{template.args.map((a) => (a.required ? `${a.name}*` : a.name)).join("、")}
                      </span>
                    )}
                  </div>
                  <p className="text-meta text-fg-secondary">
                    {template.description || "由工作区仓库文件提供"}
                  </p>
                  <p className="break-all font-mono text-meta text-fg-secondary">
                    {template.sourcePath}
                  </p>
                </div>

                <div className="flex shrink-0 items-center gap-1.5">
                  <Button
                    type="button"
                    variant="outline"
                    size="sm"
                    onClick={() => setTemplateDialog({ mode: "readonly", template })}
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

      <PromptDiagnosticList diagnostics={templateDiagnostics} ariaLabel="快捷模板解析与冲突诊断" />

      <TemplateEditDialog
        state={templateDialog}
        templates={templates}
        pending={pending}
        error={errors.template}
        onClose={() => {
          if (templateDialog && templateDialog.mode !== "readonly") {
            clearError("template");
          }
          setTemplateDialog(null);
        }}
        onSave={saveAsset}
      />

      <PromptAssetDeleteDialog
        target={deleteTarget}
        pending={pending}
        errorMessage={errors.template?.message ?? null}
        onClose={() => {
          clearError("template");
          setDeleteTarget(null);
        }}
        onConfirm={handleConfirmDelete}
      />
    </div>
  );
}
