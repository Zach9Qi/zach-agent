import { useId, useState } from "react";

import { Button } from "@/lib/ui/button";
import { Dialog } from "@/lib/ui/dialog";
import { Switch } from "@/lib/ui/switch";
import { SettingsGroup, SettingsRow } from "@/shared/settings-group";
import type { IpcError } from "@/types/ipc-common";
import type { ProfileAssetDto } from "@/types/ipc-prompts";

export interface ProfileEditDialogProps {
  open: boolean;
  profile?: ProfileAssetDto | undefined;
  pending: boolean;
  error: IpcError | null;
  onClose: () => void;
  onSave: (input: { enabled: boolean; body: string }) => Promise<boolean>;
}

function ProfileEditDialogBody({
  profile,
  pending,
  error,
  onClose,
  onSave,
}: Omit<ProfileEditDialogProps, "open">) {
  const bodyId = useId();
  const [enabled, setEnabled] = useState(() => profile?.enabled ?? true);
  const [body, setBody] = useState(() => profile?.body ?? "");

  const handleSubmit = async () => {
    const saved = await onSave({ enabled, body });
    if (saved) {
      onClose();
    }
  };

  return (
    <Dialog
      open
      size="lg"
      title="编辑个人画像（profile.md）"
      description="个人画像会自动融入每轮对话的系统指令，适合记录常用技术栈、语言与代码偏好。"
      closeDisabled={pending}
      onClose={onClose}
      onSubmit={(event) => {
        event.preventDefault();
        void handleSubmit();
      }}
      footer={
        <div className="flex items-center justify-end gap-2">
          <Button type="button" variant="outline" size="md" disabled={pending} onClick={onClose}>
            取消
          </Button>
          <Button type="submit" variant="ink" size="md" disabled={pending}>
            {pending ? "保存中…" : "保存"}
          </Button>
        </div>
      }
    >
      <div className="space-y-4">
        <SettingsGroup title="画像状态">
          <SettingsRow
            kind="action"
            label="启用个人画像"
            description={profile?.sourcePath ? `文件位置：${profile.sourcePath}` : "文件位置：profile.md"}
            control={(ids) => (
              <Switch
                {...ids}
                checked={enabled}
                disabled={pending}
                aria-label="启用个人画像"
                onCheckedChange={setEnabled}
              />
            )}
          />
        </SettingsGroup>

        <div className="space-y-1.5">
          <label htmlFor={bodyId} className="block text-ui font-medium text-fg">
            画像正文（Markdown）
          </label>
          <textarea
            id={bodyId}
            rows={9}
            value={body}
            disabled={pending}
            placeholder="例如：优先使用 TypeScript 与纯函数风格；回答尽量精炼，给出可直接验证的命令。"
            onChange={(event) => setBody(event.target.value)}
            className="w-full rounded-sm border border-border-strong bg-surface-canvas px-2.5 py-2 font-mono text-meta text-fg placeholder:text-fg-tertiary transition-colors duration-140 ease-apple focus-visible:border-accent focus-visible:ring-1 focus-visible:ring-accent focus-visible:outline-none disabled:pointer-events-none disabled:opacity-50"
          />
          <p className="text-meta text-fg-secondary">单文件上限 256 KiB，超出部分将在装配阶段截断。</p>
        </div>

        {error && (
          <div role="alert" className="rounded-sm bg-danger-soft px-3 py-2 text-ui text-danger">
            {error.message}
          </div>
        )}
      </div>
    </Dialog>
  );
}

/** 个人画像（profile.md）编辑弹窗，持久化用户长期偏好并融入对话系统指令。 */
export function ProfileEditDialog(props: ProfileEditDialogProps) {
  if (!props.open) {
    return null;
  }
  return <ProfileEditDialogBody {...props} />;
}
