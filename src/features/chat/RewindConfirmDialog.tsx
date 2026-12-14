import TriangleAlert from "~icons/lucide/triangle-alert";
import { useRef } from "react";

import { Button } from "@/lib/ui/button";
import { Dialog } from "@/lib/ui/dialog";
import { workspaceBasename } from "@/lib/workspace-path";
import type { RewindAffectedFileDto, RewindPreviewDto } from "@/types/ipc-chat";
import type { IpcError } from "@/types/ipc-common";

export interface RewindConfirmDialogProps {
  preview: RewindPreviewDto;
  currentWorkspaceRoot: string | null;
  submitting: boolean;
  submitError: IpcError | null;
  onConfirm: () => void;
  onClose: () => void;
}

function normalizeWorkspaceCompareKey(raw: string): string {
  const stripped = raw.startsWith("\\\\?\\") ? raw.slice(4) : raw;
  const isWindowsPath = /^[a-zA-Z]:[\\/]/.test(stripped) || stripped.includes("\\");
  let normalized = stripped.replace(/[\\/]+/g, isWindowsPath ? "\\" : "/");
  if (normalized.length > 1 && !/^[a-zA-Z]:\\$/.test(normalized)) {
    normalized = normalized.replace(/[\\/]+$/, "");
  }
  return isWindowsPath ? normalized.toLowerCase() : normalized;
}

function isDifferentWorkspace(snapshotRoot: string, currentRoot: string | null): boolean {
  if (currentRoot === null) return true;
  return normalizeWorkspaceCompareKey(snapshotRoot) !== normalizeWorkspaceCompareKey(currentRoot);
}

function formatByteSize(bytes: number | undefined): string | null {
  if (bytes === undefined || !Number.isFinite(bytes) || bytes < 0) return null;
  if (bytes >= 1024 * 1024) {
    return `${(bytes / (1024 * 1024)).toFixed(1)} MiB`;
  }
  if (bytes >= 1024) {
    return `${(bytes / 1024).toFixed(1)} KiB`;
  }
  return `${Math.round(bytes)} B`;
}

function describeFileAction(file: RewindAffectedFileDto): { label: string; tone: string } {
  switch (file.action) {
    case "restore":
      return { label: "恢复原内容", tone: "text-fg-secondary" };
    case "delete":
      return { label: "删除新建文件", tone: "text-danger" };
    case "unrestorable": {
      const size = formatByteSize(file.unrestorableByteLen);
      return {
        label: size ? `超限（${size}），无法自动还原` : "原文件超限，无法自动还原",
        tone: "text-warning",
      };
    }
  }
}

function describeWorkspaceScope(
  file: RewindAffectedFileDto,
  currentWorkspaceRoot: string | null,
): { label: string; title?: string; tone: string } | null {
  if (!file.insideWorkspace) {
    return { label: "工作区外", title: file.canonicalPath, tone: "text-warning" };
  }
  if (isDifferentWorkspace(file.workspaceRoot, currentWorkspaceRoot)) {
    const prefix = currentWorkspaceRoot === null ? "原工作区" : "其他工作区";
    return {
      label: `${prefix} · ${workspaceBasename(file.workspaceRoot)}`,
      title: file.workspaceRoot,
      tone: "text-fg-secondary",
    };
  }
  return null;
}

/**
 * 统一会话与文件回退确认弹窗（ADR-0023 第 5 节、patterns.md 第 7 节）：
 * 默认焦点落在安全动作「取消」，存在 `blockedReason` 时内联提示原因并禁用确认按钮。
 */
export function RewindConfirmDialog({
  preview,
  currentWorkspaceRoot,
  submitting,
  submitError,
  onConfirm,
  onClose,
}: RewindConfirmDialogProps) {
  const cancelButtonRef = useRef<HTMLButtonElement>(null);
  const blocked = Boolean(preview.blockedReason);

  return (
    <Dialog
      open
      size="md"
      title="回退到此消息"
      closeDisabled={submitting}
      initialFocusRef={cancelButtonRef}
      onClose={onClose}
      footer={
        <div className="space-y-2.5">
          {submitError && (
            <div role="alert" className="rounded-sm bg-danger-soft px-3 py-2 text-ui text-danger">
              {submitError.message}
            </div>
          )}
          <div className="flex items-center justify-end gap-2">
            <Button
              ref={cancelButtonRef}
              variant="outline"
              size="md"
              disabled={submitting}
              onClick={onClose}
            >
              取消
            </Button>
            <Button
              variant="destructive"
              size="md"
              className="px-3.5"
              disabled={submitting || blocked}
              onClick={onConfirm}
            >
              {submitting ? "回退中…" : "确认回退"}
            </Button>
          </div>
        </div>
      }
    >
      <div className="space-y-3 text-ui text-fg">
        <p className="break-words">
          {preview.subsequentUserTurns > 0
            ? `将清除本条消息、本轮回复以及后续 ${preview.subsequentUserTurns} 轮对话，并将本条内容回填到输入框。`
            : "将清除本条消息与本轮回复，并将本条内容回填到输入框。"}
        </p>

        {preview.affectedFiles.length > 0 ? (
          <div className="space-y-1.5">
            <p className="text-meta font-medium text-fg-secondary">
              受影响文件（{preview.affectedFiles.length}）
            </p>
            <ul
              aria-label="受影响文件清单"
              className="divide-y divide-hairline rounded-sm border border-hairline bg-surface-subtle"
            >
              {preview.affectedFiles.map((file) => {
                const action = describeFileAction(file);
                const scope = describeWorkspaceScope(file, currentWorkspaceRoot);
                return (
                  <li
                    key={file.canonicalPath}
                    className="flex items-start justify-between gap-3 px-3 py-2"
                  >
                    <div className="min-w-0 flex-1 space-y-0.5">
                      <p
                        title={file.canonicalPath}
                        className="font-mono text-code break-all text-fg"
                      >
                        {file.displayPath}
                      </p>
                      {scope && (
                        <p title={scope.title} className={`text-meta ${scope.tone}`}>
                          {scope.label}
                        </p>
                      )}
                    </div>
                    <span className={`shrink-0 pt-0.5 text-meta ${action.tone}`}>
                      {action.label}
                    </span>
                  </li>
                );
              })}
            </ul>
          </div>
        ) : (
          <p className="rounded-sm bg-surface-subtle px-3 py-2 text-meta text-fg-secondary">
            本次回退不涉及文件变更（仅回退对话）
          </p>
        )}

        {preview.hasTerminalExec && (
          <div className="flex items-start gap-2 rounded-sm bg-warning-soft px-3 py-2 text-ui text-warning">
            <TriangleAlert size={16} strokeWidth={1.6} aria-hidden className="mt-0.5 shrink-0" />
            <span className="min-w-0 flex-1">
              相关轮次执行过终端命令，终端产生的文件或环境改动不会被自动回退。
            </span>
          </div>
        )}

        {preview.blockedReason && (
          <div role="alert" className="rounded-sm bg-danger-soft px-3 py-2 text-ui text-danger">
            无法执行回退：{preview.blockedReason}
          </div>
        )}
      </div>
    </Dialog>
  );
}
