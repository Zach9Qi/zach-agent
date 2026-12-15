import { useId, useState } from "react";

import { Button } from "@/lib/ui/button";
import { Dialog } from "@/lib/ui/dialog";
import { Select } from "@/lib/ui/select";
import { Switch } from "@/lib/ui/switch";
import { TextField } from "@/lib/ui/text-field";
import { SettingsGroup, SettingsRow } from "@/shared/settings-group";
import type { IpcError } from "@/types/ipc-common";
import type { PresetAssetDto, PromptAssetSaveInput } from "@/types/ipc-prompts";

import {
  APPROVAL_MODE_SELECT_OPTIONS,
  buildSavePresetInput,
  createDuplicatePresetDraft,
  createEditPresetDraft,
  createPresetDraft,
  generateUniqueAssetSlug,
  hasPresetAdvancedOverrides,
  type PresetDraft,
  REASONING_EFFORT_SELECT_OPTIONS,
} from "./prompt-asset-draft";

export type PresetDialogState =
  | { mode: "create" }
  | { mode: "duplicate"; source: PresetAssetDto }
  | { mode: "edit"; preset: PresetAssetDto };

export interface PresetEditDialogProps {
  state: PresetDialogState | null;
  presets: readonly PresetAssetDto[];
  pending: boolean;
  error: IpcError | null;
  onClose: () => void;
  onSave: (input: PromptAssetSaveInput) => Promise<boolean>;
}

function buildInitialPresetDraft(state: PresetDialogState, presets: readonly PresetAssetDto[]): PresetDraft {
  if (state.mode === "create") return createPresetDraft(presets);
  if (state.mode === "duplicate") return createDuplicatePresetDraft(state.source, presets);
  return createEditPresetDraft(state.preset);
}

function PresetEditDialogBody({
  state,
  presets,
  pending,
  error,
  onClose,
  onSave,
}: Omit<PresetEditDialogProps, "state"> & { state: PresetDialogState }) {
  const bodyId = useId();
  const [draft, setDraft] = useState<PresetDraft>(() => buildInitialPresetDraft(state, presets));
  const [showAdvanced, setShowAdvanced] = useState(() =>
    hasPresetAdvancedOverrides(buildInitialPresetDraft(state, presets)),
  );
  const [validationError, setValidationError] = useState<string | null>(null);

  const isEdit = state.mode === "edit";
  const existingIds = presets.map((item) => item.id);
  const dialogTitle =
    state.mode === "create"
      ? "新建角色预设"
      : state.mode === "duplicate"
        ? `基于「${state.source.name}」复制预设`
        : `编辑预设「${state.preset.name}」`;

  const handleNameChange = (value: string) => {
    setValidationError(null);
    setDraft((prev) => {
      if (isEdit || prev.idTouched) {
        return { ...prev, name: value };
      }
      return {
        ...prev,
        name: value,
        id: generateUniqueAssetSlug(value, existingIds, "preset"),
      };
    });
  };

  const handleSubmit = async () => {
    const built = buildSavePresetInput(draft, !isEdit, existingIds);
    if (!built.ok) {
      setValidationError(built.message);
      return;
    }
    setValidationError(null);
    const saved = await onSave(built.input);
    if (saved) {
      onClose();
    }
  };

  const displayError = validationError ?? error?.message ?? null;

  return (
    <Dialog
      open
      size="lg"
      title={dialogTitle}
      description="预设保存到全局 presets/ 目录，启用后可在对话输入舱与设置默认预设中直接选用。"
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
            {pending ? "保存中…" : isEdit ? "保存修改" : "创建预设"}
          </Button>
        </div>
      }
    >
      <div className="space-y-4">
        <SettingsGroup title="基础信息">
          <SettingsRow
            label="预设名称"
            control={(ids) => (
              <TextField
                {...ids}
                width="field"
                value={draft.name}
                disabled={pending}
                placeholder="例如：架构审查员"
                onChange={(event) => handleNameChange(event.target.value)}
              />
            )}
          />
          <SettingsRow
            label="预设 ID"
            description="对应 presets/<id>.md 文件名，创建后不可更改。"
            control={(ids) => (
              <TextField
                {...ids}
                width="field"
                mono
                value={draft.id}
                disabled={pending || isEdit}
                placeholder="例如：arch-reviewer"
                onChange={(event) => {
                  setValidationError(null);
                  setDraft((prev) => ({ ...prev, id: event.target.value, idTouched: true }));
                }}
              />
            )}
          />
          <SettingsRow
            label="简要说明"
            control={(ids) => (
              <TextField
                {...ids}
                width="field"
                value={draft.description}
                disabled={pending}
                placeholder="一句话概括该角色适用场景"
                onChange={(event) =>
                  setDraft((prev) => ({ ...prev, description: event.target.value }))
                }
              />
            )}
          />
          <SettingsRow
            kind="action"
            label="启用此预设"
            control={(ids) => (
              <Switch
                {...ids}
                checked={draft.enabled}
                disabled={pending}
                aria-label="启用此预设"
                onCheckedChange={(checked) => setDraft((prev) => ({ ...prev, enabled: checked }))}
              />
            )}
          />
        </SettingsGroup>

        <div>
          <Button
            type="button"
            variant="plain"
            size="sm"
            onClick={() => setShowAdvanced((prev) => !prev)}
          >
            {showAdvanced ? "收起行为覆盖配置" : "展开行为覆盖配置（模型 / 思考 / 权限 / 白名单）"}
          </Button>
        </div>

        {showAdvanced && (
          <SettingsGroup title="默认参数与白名单覆盖（可选）">
            <SettingsRow
              label="默认模型"
              control={(ids) => (
                <TextField
                  {...ids}
                  width="field"
                  mono
                  value={draft.defaultModel}
                  disabled={pending}
                  placeholder="留空跟随当前配置"
                  onChange={(event) => {
                    setValidationError(null);
                    setDraft((prev) => ({ ...prev, defaultModel: event.target.value }));
                  }}
                />
              )}
            />
            <SettingsRow
              label="思考深度"
              control={(ids) => (
                <Select
                  {...ids}
                  value={draft.defaultReasoningEffort}
                  options={REASONING_EFFORT_SELECT_OPTIONS}
                  disabled={pending}
                  onValueChange={(value) =>
                    setDraft((prev) => ({ ...prev, defaultReasoningEffort: value }))
                  }
                />
              )}
            />
            <SettingsRow
              label="权限模式"
              control={(ids) => (
                <Select
                  {...ids}
                  value={draft.defaultApprovalMode}
                  options={APPROVAL_MODE_SELECT_OPTIONS}
                  disabled={pending}
                  onValueChange={(value) =>
                    setDraft((prev) => ({ ...prev, defaultApprovalMode: value }))
                  }
                />
              )}
            />
            <SettingsRow
              label="允许工具"
              description="英文逗号分隔，留空表示不限制工具。"
              control={(ids) => (
                <TextField
                  {...ids}
                  width="field"
                  mono
                  value={draft.allowedToolsInput}
                  disabled={pending}
                  placeholder="例如：read, grep, find"
                  onChange={(event) =>
                    setDraft((prev) => ({ ...prev, allowedToolsInput: event.target.value }))
                  }
                />
              )}
            />
            <SettingsRow
              label="允许技能"
              description="英文逗号分隔，留空表示开放全部技能。"
              control={(ids) => (
                <TextField
                  {...ids}
                  width="field"
                  mono
                  value={draft.allowedSkillsInput}
                  disabled={pending}
                  placeholder="例如：repo-review"
                  onChange={(event) =>
                    setDraft((prev) => ({ ...prev, allowedSkillsInput: event.target.value }))
                  }
                />
              )}
            />
          </SettingsGroup>
        )}

        <div className="space-y-1.5">
          <label htmlFor={bodyId} className="block text-ui font-medium text-fg">
            角色提示词正文（Markdown）
          </label>
          <textarea
            id={bodyId}
            rows={7}
            value={draft.body}
            disabled={pending}
            placeholder="定义该预设的身份职责、约束清单与输出要求…"
            onChange={(event) => setDraft((prev) => ({ ...prev, body: event.target.value }))}
            className="w-full rounded-sm border border-border-strong bg-surface-canvas px-2.5 py-2 font-mono text-meta text-fg placeholder:text-fg-tertiary transition-colors duration-140 ease-apple focus-visible:border-accent focus-visible:ring-1 focus-visible:ring-accent focus-visible:outline-none disabled:pointer-events-none disabled:opacity-50"
          />
        </div>

        {displayError && (
          <div role="alert" className="rounded-sm bg-danger-soft px-3 py-2 text-ui text-danger">
            {displayError}
          </div>
        )}
      </div>
    </Dialog>
  );
}

/** 新建、复制与编辑自定义角色预设弹窗。 */
export function PresetEditDialog({ state, ...rest }: PresetEditDialogProps) {
  if (!state) {
    return null;
  }
  const dialogKey =
    state.mode === "create"
      ? "create"
      : state.mode === "duplicate"
        ? `duplicate:${state.source.id}`
        : `edit:${state.preset.id}`;
  return <PresetEditDialogBody key={dialogKey} state={state} {...rest} />;
}
