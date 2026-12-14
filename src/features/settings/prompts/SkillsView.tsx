import { useCallback, useEffect, useRef, useState, type DragEvent } from "react";
import AlertTriangle from "~icons/lucide/alert-triangle";
import FolderOpen from "~icons/lucide/folder-open";
import FolderPlus from "~icons/lucide/folder-plus";
import Trash2 from "~icons/lucide/trash-2";

import { cn } from "@/lib/cn";
import { Button } from "@/lib/ui/button";
import { Dialog } from "@/lib/ui/dialog";
import { normalizeIpcError } from "@/services/ipc-error";
import { pickSkillDirectory, watchSkillDirectoryDrops } from "@/services/prompts";
import { SettingsGroup } from "@/shared/settings-group";
import type { SkillSummaryDto } from "@/types/ipc-prompts";

import { PromptAssetDeleteDialog, type PromptAssetDeleteTarget } from "./PromptAssetDeleteDialog";
import { PromptDiagnosticList, WorkspaceScopeEmptyNotice } from "./PromptDiagnosticList";
import { partitionDiagnostics } from "./prompt-asset-draft";
import {
  formatSkillInvocationLabel,
  formatSkillScopeLabel,
  splitSkillsByScope,
} from "./template-skill-draft";
import type { PromptAssetsController } from "./use-prompt-assets";

export interface SkillsViewProps {
  controller: PromptAssetsController;
  active?: boolean;
}

interface SkillRowProps {
  skill: SkillSummaryDto;
  onDelete?: () => void;
}

function SkillRowItem({ skill, onDelete }: SkillRowProps) {
  const showIdCode = skill.displayName !== skill.id;
  return (
    <li className="flex items-start justify-between gap-4 px-4 py-3">
      <div className="min-w-0 flex-1 space-y-1">
        <div className="flex flex-wrap items-center gap-2">
          <span className="text-ui font-medium text-fg">{skill.displayName}</span>
          {showIdCode && (
            <code className="font-mono text-meta text-fg-secondary">{skill.id}</code>
          )}
          <span className="rounded-sm border border-hairline bg-surface-subtle px-1.5 py-0.5 text-meta text-fg-secondary">
            {formatSkillScopeLabel(skill.scope)}
          </span>
          <span className="rounded-sm border border-hairline bg-surface-subtle px-1.5 py-0.5 text-meta text-fg-secondary">
            {formatSkillInvocationLabel(skill.invocation)}
          </span>
          {skill.domains.length > 0 && (
            <span className="text-meta text-fg-secondary">
              {skill.domains.join(" · ")}
            </span>
          )}
        </div>
        <p className="text-meta text-fg-secondary">
          {skill.description || "暂无技能说明"}
        </p>
        <p className="break-all font-mono text-meta text-fg-secondary">{skill.sourcePath}</p>
        {skill.missingTools.length > 0 && (
          <p
            role="status"
            className="inline-flex items-center gap-1.5 rounded-sm bg-warning-soft px-2 py-1 text-meta text-warning"
          >
            <AlertTriangle className="h-3.5 w-3.5 shrink-0" aria-hidden="true" />
            <span>
              缺少所需工具依赖（{skill.missingTools.join("、")}），当前不会向模型暴露此技能
            </span>
          </p>
        )}
      </div>

      {onDelete && !skill.readonly && (
        <div className="flex shrink-0 items-center">
          <Button
            type="button"
            variant="plain"
            size="icon-md"
            aria-label={`删除技能 ${skill.displayName}`}
            onClick={onDelete}
          >
            <Trash2 className="h-3.5 w-3.5 text-fg-tertiary" aria-hidden="true" />
          </Button>
        </div>
      )}
    </li>
  );
}

/** 设置页「指令与技能 -> 技能」子视图：全局技能文件夹导入/拖放与删除、工作区只读技能与诊断。 */
export function SkillsView({ controller, active = true }: SkillsViewProps) {
  const { snapshot, pending, errors, clearError, importSkill, deleteAsset, openDir } = controller;
  const [isDraggingOver, setIsDraggingOver] = useState(false);
  const [picking, setPicking] = useState(false);
  const [dropError, setDropError] = useState<string | null>(null);
  const [importNotice, setImportNotice] = useState<string | null>(null);
  const [conflict, setConflict] = useState<{ sourceDir: string; message: string } | null>(null);
  const [deleteTarget, setDeleteTarget] = useState<PromptAssetDeleteTarget | null>(null);

  const cancelConflictRef = useRef<HTMLButtonElement>(null);
  const mountedRef = useRef(true);
  const importHandlerRef = useRef<(sourceDir: string) => void>(() => undefined);

  useEffect(() => {
    mountedRef.current = true;
    return () => {
      mountedRef.current = false;
    };
  }, []);

  const runInitialImport = useCallback(
    async (sourceDir: string) => {
      setDropError(null);
      setImportNotice(null);
      const outcome = await importSkill({ sourceDir, overwrite: false });
      if (!mountedRef.current) return;
      if (outcome.ok) {
        const prefix = outcome.result.replacedExisting ? "已覆盖更新技能" : "已导入技能";
        setImportNotice(
          `${prefix}「${outcome.result.skill.displayName}」（${outcome.result.fileCount} 个文件）`,
        );
      } else if (outcome.conflict) {
        setConflict({ sourceDir, message: outcome.error.message });
      }
    },
    [importSkill],
  );

  useEffect(() => {
    importHandlerRef.current = (sourceDir: string) => {
      void runInitialImport(sourceDir);
    };
  }, [runInitialImport]);

  const dropsActive = active && conflict === null && deleteTarget === null;

  useEffect(() => {
    if (!dropsActive) {
      return;
    }
    const abortController = new AbortController();
    void watchSkillDirectoryDrops({
      signal: abortController.signal,
      onEvent: (event) => {
        if (event.kind === "enter") {
          setIsDraggingOver(true);
        } else if (event.kind === "leave") {
          setIsDraggingOver(false);
        } else {
          setIsDraggingOver(false);
          if (event.paths.length === 0) {
            setImportNotice(null);
            setDropError("未检测到有效的本地技能目录路径");
          } else if (event.paths.length > 1) {
            setImportNotice(null);
            setDropError("每次仅支持拖入 1 个技能目录");
          } else {
            const firstPath = event.paths[0];
            if (firstPath) {
              importHandlerRef.current(firstPath);
            }
          }
        }
      },
    }).catch(() => undefined);

    return () => {
      abortController.abort();
      setIsDraggingOver(false);
    };
  }, [dropsActive]);

  if (!snapshot) {
    return null;
  }

  const { skills, workspaceRoot, workspaceTrusted, diagnostics } = snapshot;
  const { globalSkills, readonlySkills } = splitSkillsByScope(skills);
  const { skillDiagnostics } = partitionDiagnostics(diagnostics);

  const handlePickSkillDir = async () => {
    if (picking || pending) return;
    setDropError(null);
    setImportNotice(null);
    clearError("skill");
    setPicking(true);
    try {
      const selected = await pickSkillDirectory();
      if (selected) {
        await runInitialImport(selected);
      }
    } catch (error) {
      if (mountedRef.current) {
        setDropError(normalizeIpcError(error).message);
      }
    } finally {
      if (mountedRef.current) {
        setPicking(false);
      }
    }
  };

  const handleConfirmOverwrite = async () => {
    if (!conflict) return;
    setDropError(null);
    setImportNotice(null);
    const outcome = await importSkill({ sourceDir: conflict.sourceDir, overwrite: true });
    if (!mountedRef.current) return;
    if (outcome.ok) {
      setConflict(null);
      setImportNotice(
        `已覆盖更新技能「${outcome.result.skill.displayName}」（${outcome.result.fileCount} 个文件）`,
      );
    }
  };

  const handleConfirmDelete = async () => {
    if (!deleteTarget) return;
    const ok = await deleteAsset({ kind: "skill", id: deleteTarget.id, scope: "global" });
    if (ok && mountedRef.current) {
      setImportNotice(null);
      setDeleteTarget(null);
    }
  };

  const handleDomDragOver = (event: DragEvent<HTMLDivElement>) => {
    if (!event.dataTransfer.types.includes("Files")) return;
    event.preventDefault();
    setIsDraggingOver(true);
  };

  const handleDomDragLeave = (event: DragEvent<HTMLDivElement>) => {
    if (!event.currentTarget.contains(event.relatedTarget as Node | null)) {
      setIsDraggingOver(false);
    }
  };

  const handleDomDrop = (event: DragEvent<HTMLDivElement>) => {
    event.preventDefault();
    setIsDraggingOver(false);
  };

  const showDraggingOver = dropsActive && isDraggingOver;
  const inlineSkillError =
    dropError ?? (conflict === null && deleteTarget === null ? errors.skill?.message ?? null : null);

  return (
    <div
      className="space-y-6"
      onDragOver={handleDomDragOver}
      onDragLeave={handleDomDragLeave}
      onDrop={handleDomDrop}
    >
      <div className="space-y-2">
        <SettingsGroup
          title="全局技能"
          action={
            <div className="flex items-center gap-2">
              <Button
                type="button"
                variant="plain"
                size="md"
                onClick={() => void openDir("skills")}
              >
                <FolderOpen className="h-3.5 w-3.5" aria-hidden="true" />
                打开目录
              </Button>
              <Button
                type="button"
                variant="outline"
                size="md"
                disabled={pending || picking}
                onClick={() => void handlePickSkillDir()}
              >
                <FolderPlus className="h-3.5 w-3.5" aria-hidden="true" />
                {picking ? "选择中…" : "导入技能"}
              </Button>
            </div>
          }
        >
          <div
            aria-label="技能目录拖放导入区"
            className={cn(
              "flex items-center gap-2 border-b border-hairline px-4 py-2.5 text-meta transition-colors duration-140 ease-apple",
              showDraggingOver
                ? "bg-accent-tint text-accent"
                : "text-fg-secondary",
            )}
          >
            <FolderPlus className="h-3.5 w-3.5 shrink-0" aria-hidden="true" />
            <span>
              {showDraggingOver
                ? "松开鼠标以导入该技能目录"
                : "可将包含 SKILL.md 的本地技能文件夹直接拖放至此导入（单包最多 100 个文件、10 MiB）。"}
            </span>
          </div>

          {globalSkills.length === 0 ? (
            <div className="px-4 py-4 text-ui text-fg-secondary">
              暂无全局技能。点击「导入技能」或拖入技能目录后，即可在对话中自动匹配或通过 /skill 显式调用。
            </div>
          ) : (
            <ul aria-label="全局技能列表" className="divide-y divide-hairline">
              {globalSkills.map((skill) => (
                <SkillRowItem
                  key={skill.sourcePath}
                  skill={skill}
                  onDelete={() => {
                    clearError("skill");
                    setDropError(null);
                    setDeleteTarget({
                      kind: "skill",
                      id: skill.id,
                      label: skill.displayName,
                    });
                  }}
                />
              ))}
            </ul>
          )}
        </SettingsGroup>

        {importNotice && (
          <div
            role="status"
            className="rounded-sm border border-hairline bg-surface-subtle px-3 py-2 text-ui text-fg"
          >
            {importNotice}
          </div>
        )}
        {errors.dir && (
          <div role="alert" className="rounded-sm bg-danger-soft px-3 py-2 text-ui text-danger">
            {errors.dir.message}
          </div>
        )}
        {inlineSkillError && (
          <div role="alert" className="rounded-sm bg-danger-soft px-3 py-2 text-ui text-danger">
            {inlineSkillError}
          </div>
        )}
      </div>

      <SettingsGroup title="工作区技能（只读）">
        {readonlySkills.length === 0 ? (
          <WorkspaceScopeEmptyNotice
            workspaceRoot={workspaceRoot}
            workspaceTrusted={workspaceTrusted}
            assetLabel="工作区技能"
            trustedEmptyHint="当前受信任工作区未发现 .zach/skills/、.agents/skills/ 或 .claude/skills/ 技能。"
            unboundEmptyHint="未关联打开的工作区目录；打开并信任项目后将在此展示其只读技能。"
          />
        ) : (
          <ul aria-label="工作区技能列表" className="divide-y divide-hairline">
            {readonlySkills.map((skill) => (
              <SkillRowItem key={`${skill.scope}:${skill.sourcePath}`} skill={skill} />
            ))}
          </ul>
        )}
      </SettingsGroup>

      <PromptDiagnosticList diagnostics={skillDiagnostics} ariaLabel="技能加载与依赖诊断" />

      {conflict && (
        <Dialog
          open
          size="sm"
          title="覆盖已有技能？"
          description={conflict.message}
          closeDisabled={pending}
          initialFocusRef={cancelConflictRef}
          onClose={() => {
            clearError("skill");
            setConflict(null);
          }}
          footer={
            <div className="space-y-2.5">
              {errors.skill && (
                <div role="alert" className="rounded-sm bg-danger-soft px-3 py-2 text-ui text-danger">
                  {errors.skill.message}
                </div>
              )}
              <div className="flex items-center justify-end gap-2">
                <Button
                  ref={cancelConflictRef}
                  type="button"
                  variant="outline"
                  size="md"
                  disabled={pending}
                  onClick={() => {
                    clearError("skill");
                    setConflict(null);
                  }}
                >
                  取消
                </Button>
                <Button
                  type="button"
                  variant="destructive"
                  size="md"
                  disabled={pending}
                  onClick={() => void handleConfirmOverwrite()}
                >
                  {pending ? "覆盖中…" : "确认覆盖"}
                </Button>
              </div>
            </div>
          }
        >
          <div className="space-y-2 text-ui text-fg-secondary">
            <p>确认后将使用以下源目录内容替换全局 skills/ 中的同名技能目录：</p>
            <p className="break-all rounded-sm bg-surface-subtle px-2.5 py-1.5 font-mono text-meta text-fg">
              {conflict.sourceDir}
            </p>
          </div>
        </Dialog>
      )}

      <PromptAssetDeleteDialog
        target={deleteTarget}
        pending={pending}
        errorMessage={errors.skill?.message ?? null}
        onClose={() => {
          clearError("skill");
          setDeleteTarget(null);
        }}
        onConfirm={handleConfirmDelete}
      />
    </div>
  );
}
