import { useRef } from "react";

import { Button } from "@/lib/ui/button";
import { Dialog } from "@/lib/ui/dialog";

export type PromptAssetDeleteKind = "preset" | "rule" | "skill" | "template";

export interface PromptAssetDeleteTarget {
  kind: PromptAssetDeleteKind;
  id: string;
  label: string;
}

const DELETE_TARGET_COPY: Readonly<
  Record<
    PromptAssetDeleteKind,
    {
      noun: string;
      relPath: (id: string) => string;
      unit: string;
      impact: string;
    }
  >
> = {
  preset: {
    noun: "预设",
    relPath: (id) => `presets/${id}.md`,
    unit: "文件",
    impact: "删除后若当前默认预设正指向此预设，系统将自动回退为「通用」模式。",
  },
  rule: {
    noun: "规则",
    relPath: (id) => `rules/${id}.md`,
    unit: "文件",
    impact: "删除后该规则将不再注入后续会话的系统提示词中。",
  },
  skill: {
    noun: "技能",
    relPath: (id) => `skills/${id}/`,
    unit: "文件夹",
    impact: "删除后该全局技能目录及全部附属资源将被永久移除，无法再通过 /skill 调用。",
  },
  template: {
    noun: "快捷模板",
    relPath: (id) => `templates/${id}.md`,
    unit: "文件",
    impact: "删除后该模板将从对话输入舱的 / 斜杠菜单中移除。",
  },
};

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

  const meta = DELETE_TARGET_COPY[target.kind];
  const title = `删除${meta.noun}「${target.label}」？`;
  const relativePath = meta.relPath(target.id);

  return (
    <Dialog
      open
      size="sm"
      title={title}
      description={`该操作将永久移除全局目录中的 ${relativePath} ${meta.unit}。`}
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
        <p>{meta.impact}</p>
        {errorMessage && (
          <div role="alert" className="rounded-sm bg-danger-soft px-3 py-2 text-ui text-danger">
            {errorMessage}
          </div>
        )}
      </div>
    </Dialog>
  );
}
