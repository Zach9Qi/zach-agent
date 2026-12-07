import { useRef, useState } from "react";

import { Button } from "@/lib/ui/button";
import { Dialog } from "@/lib/ui/dialog";
import { normalizeIpcError } from "@/services/chat";
import type { IpcError } from "@/types/ipc-common";
import type { ProviderProfileDto } from "@/types/ipc-provider";

export interface ProviderDeleteDialogProps {
  target: ProviderProfileDto;
  isActiveProfile: boolean;
  configReady: boolean;
  onClose: () => void;
  onDeleted: (profileId: string) => void;
  onDeleteProfile: (profileId: string) => Promise<void>;
}

export function ProviderDeleteDialog({
  target,
  isActiveProfile,
  configReady,
  onClose,
  onDeleted,
  onDeleteProfile,
}: ProviderDeleteDialogProps) {
  const [deleting, setDeleting] = useState(false);
  const [deleteError, setDeleteError] = useState<IpcError | null>(null);
  const cancelDeleteRef = useRef<HTMLButtonElement>(null);

  function handleClose() {
    if (deleting) return;
    onClose();
  }

  async function handleConfirmDelete() {
    if (!configReady || deleting) return;
    const targetId = target.id;
    setDeleting(true);
    setDeleteError(null);

    try {
      await onDeleteProfile(targetId);
      onDeleted(targetId);
    } catch (error) {
      setDeleteError(normalizeIpcError(error));
    } finally {
      setDeleting(false);
    }
  }

  return (
    <Dialog
      open
      size="sm"
      title="删除连接配置"
      closeDisabled={deleting}
      initialFocusRef={cancelDeleteRef}
      onClose={handleClose}
      footer={
        <div className="space-y-2.5">
          {deleteError && (
            <div role="alert" className="rounded-sm bg-danger-soft px-3 py-2 text-ui text-danger">
              {deleteError.message}
            </div>
          )}
          <div className="flex items-center justify-end gap-2">
            <Button
              ref={cancelDeleteRef}
              variant="outline"
              className="h-8 px-3"
              disabled={deleting}
              onClick={handleClose}
            >
              取消
            </Button>
            <Button
              variant="destructive"
              className="h-8 px-3.5"
              disabled={deleting}
              onClick={() => void handleConfirmDelete()}
            >
              {deleting ? "删除中..." : "确认删除"}
            </Button>
          </div>
        </div>
      }
    >
      <div className="space-y-2 text-ui text-fg">
        <p className="break-words">
          确定删除连接配置「{target.name}」吗？此操作将同时清除该配置保存在系统钥匙串中的 API
          密钥，且无法撤销。
        </p>
        {isActiveProfile && (
          <p className="text-meta text-fg-secondary">
            该配置当前处于激活状态，删除后将自动切换至其余可用配置或清空激活模型。
          </p>
        )}
      </div>
    </Dialog>
  );
}
