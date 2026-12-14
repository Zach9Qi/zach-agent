import FolderOpen from "~icons/lucide/folder-open";
import { useEffect, useRef, useState } from "react";

import { Button } from "@/lib/ui/button";
import { Dialog } from "@/lib/ui/dialog";
import { normalizeIpcError } from "@/services/chat";
import type { IpcError } from "@/types/ipc-common";
import type { WorkspaceContentTrust } from "@/types/ipc-policy";

export interface WorkspaceContentTrustDialogProps {
  workspaceRoot: string;
  onConfirm: (decision: WorkspaceContentTrust) => Promise<void>;
  onClose: () => void;
}

/**
 * 外部目录首次一次性内容信任确认对话框（ADR-0032 第 3 节、patterns.md 第 7 节）：
 * 默认焦点落于安全侧「暂不信任」，主动作「信任此工作区」居右；Escape / 遮罩关闭保留未决态。
 */
export function WorkspaceContentTrustDialog({
  workspaceRoot,
  onConfirm,
  onClose,
}: WorkspaceContentTrustDialogProps) {
  const [submitting, setSubmitting] = useState<WorkspaceContentTrust | null>(null);
  const [submitError, setSubmitError] = useState<IpcError | null>(null);
  const untrustedButtonRef = useRef<HTMLButtonElement>(null);
  const mountedRef = useRef(true);

  useEffect(() => {
    mountedRef.current = true;
    return () => {
      mountedRef.current = false;
    };
  }, []);

  async function handleDecision(decision: WorkspaceContentTrust) {
    if (submitting !== null) return;
    setSubmitting(decision);
    setSubmitError(null);
    try {
      await onConfirm(decision);
    } catch (error: unknown) {
      if (mountedRef.current) {
        setSubmitError(normalizeIpcError(error));
      }
    } finally {
      if (mountedRef.current) {
        setSubmitting(null);
      }
    }
  }

  return (
    <Dialog
      open
      size="md"
      title="是否信任此工作区内容？"
      closeDisabled={submitting !== null}
      initialFocusRef={untrustedButtonRef}
      onClose={() => {
        if (submitting === null) {
          onClose();
        }
      }}
      footer={
        <div className="space-y-2.5">
          {submitError && (
            <div role="alert" className="rounded-sm bg-danger-soft px-3 py-2 text-ui text-danger">
              {submitError.message}
            </div>
          )}
          <div className="flex items-center justify-end gap-2">
            <Button
              ref={untrustedButtonRef}
              variant="outline"
              size="md"
              disabled={submitting !== null}
              onClick={() => void handleDecision("untrusted")}
            >
              {submitting === "untrusted" ? "正在保存…" : "暂不信任"}
            </Button>
            <Button
              variant="ink"
              size="md"
              className="px-3.5"
              disabled={submitting !== null}
              onClick={() => void handleDecision("trusted")}
            >
              {submitting === "trusted" ? "正在保存…" : "信任此工作区"}
            </Button>
          </div>
        </div>
      }
    >
      <div className="space-y-3 text-ui text-fg">
        <div className="flex items-center gap-2 rounded-sm border border-hairline bg-surface-subtle px-3 py-2">
          <FolderOpen size={15} strokeWidth={1.6} aria-hidden className="shrink-0 text-fg-secondary" />
          <code title={workspaceRoot} className="min-w-0 font-mono text-code break-all text-fg">
            {workspaceRoot}
          </code>
        </div>
        <p className="break-words text-fg">
          信任后将自动加载该目录内的规则文件与局部技能；文件写入与终端命令仍按会话权限模式审批。
        </p>
      </div>
    </Dialog>
  );
}
