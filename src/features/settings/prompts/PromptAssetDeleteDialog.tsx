import { useRef } from "react";

import { Button } from "@/lib/ui/button";
import { Dialog } from "@/lib/ui/dialog";

export interface PromptAssetDeleteTarget {
  kind: "preset" | "rule";
  id: string;
  label: string;
}

export interface PromptAssetDeleteDialogProps {
  target: PromptAssetDeleteTarget | null;
  pending: boolean;
  errorMessage?: string | null;
  onClose: () => void;
  onConfirm: () => Promise<void> | void;
}

/** 自定义预设与全局规则删除确认弹窗：默认焦点停留在「取消」按钮，危险操作采用 destructive 变体。 */
export function PromptAssetDeleteDialog({
  target,
  pending,
  errorMessage,
  onClose,
  onConfirm,
}: PromptAssetDeleteDialogProps) {
  const cancelRef = useRef<HTMLButtonElement>(null);

  if (!target) {
    return null;
  }

  const isPreset = target.kind === "preset";
  const title = isPreset ? `删除预设「${target.label}」？` : `删除规则「${target.label}」？`;
  const relativePath = isPreset ? `presets/${target.id}.md` : `rules/${target.id}.md`;

  return (
    <Dialog
      open
      size="sm"
      title={title}
      description={`该操作将永久移除全局目录中的 ${relativePath} 文件。`}
      closeDisabled={pending}
      initialFocusRef={cancelRef}
      onClose={onClose}
      footer={
        <div className="flex items-center justify-end gap-2">
          <Button
            ref={cancelRef}
            type="button"
            variant="outline"
            size="md"
            disabled={pending}
            onClick={onClose}
          >
            取消
          </Button>
          <Button
            type="button"
            variant="destructive"
            size="md"
            disabled={pending}
            onClick={() => void onConfirm()}
          >
            {pending ? "删除中…" : "确认删除"}
          </Button>
        </div>
      }
    >
      <div className="space-y-3 text-ui text-fg-secondary">
        <p>
          {isPreset
            ? "删除后若当前默认预设正指向此预设，系统将自动回退为「通用」模式。"
            : "删除后该规则将不再注入后续会话的系统提示词中。"}
        </p>
        {errorMessage && (
          <div role="alert" className="rounded-sm bg-danger-soft px-3 py-2 text-ui text-danger">
            {errorMessage}
          </div>
        )}
      </div>
    </Dialog>
  );
}
