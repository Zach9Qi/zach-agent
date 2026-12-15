import { useId, useState } from "react";

import { Button } from "@/lib/ui/button";
import { Dialog } from "@/lib/ui/dialog";
import { Switch } from "@/lib/ui/switch";
import { TextField } from "@/lib/ui/text-field";
import { SettingsGroup, SettingsRow } from "@/shared/settings-group";
import type { IpcError } from "@/types/ipc-common";
import type { PromptAssetSaveInput, RuleSummaryDto } from "@/types/ipc-prompts";

import {
  buildSaveRuleInput,
  createEditRuleDraft,
  createRuleDraft,
  generateUniqueAssetSlug,
  type RuleDraft,
} from "./prompt-asset-draft";

export type RuleDialogState =
  | { mode: "create" }
  | { mode: "edit"; rule: RuleSummaryDto }
  | { mode: "readonly"; rule: RuleSummaryDto };

export interface RuleEditDialogProps {
  state: RuleDialogState | null;
  rules: readonly RuleSummaryDto[];
  pending: boolean;
  error: IpcError | null;
  onClose: () => void;
  onSave: (input: PromptAssetSaveInput) => Promise<boolean>;
}

function RuleEditDialogBody({
  state,
  rules,
  pending,
  error,
  onClose,
  onSave,
}: Omit<RuleEditDialogProps, "state"> & { state: RuleDialogState }) {
  const bodyId = useId();
  const [draft, setDraft] = useState<RuleDraft>(() =>
    state.mode === "create" ? createRuleDraft(rules) : createEditRuleDraft(state.rule),
  );
  const [validationError, setValidationError] = useState<string | null>(null);

  const isReadonly = state.mode === "readonly";
  const isEdit = state.mode === "edit";
  const existingGlobalIds = rules.filter((item) => item.scope === "global").map((item) => item.id);

  const dialogTitle =
    state.mode === "create"
      ? "新建全局规则"
      : isReadonly
        ? `查看工作区规则「${state.rule.title}」`
        : `编辑规则「${state.rule.title}」`;

  const dialogDescription = isReadonly
    ? `来自受信任工作区（${state.rule.sourcePath}），由仓库文件维护，不可在设置中修改。`
    : "全局规则保存在 rules/ 目录，已启用规则会自动融入对话系统指令（合并上限 24 KiB）。";

  const handleTitleChange = (value: string) => {
    setValidationError(null);
    setDraft((prev) => {
      if (isEdit || isReadonly || prev.idTouched) {
        return { ...prev, title: value };
      }
      return {
        ...prev,
        title: value,
        id: generateUniqueAssetSlug(value, existingGlobalIds, "rule"),
      };
    });
  };

  const handleSubmit = async () => {
    if (isReadonly) {
      onClose();
      return;
    }
    const built = buildSaveRuleInput(draft, !isEdit, existingGlobalIds);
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

  const displayError = isReadonly ? null : (validationError ?? error?.message ?? null);

  return (
    <Dialog
      open
      size="lg"
      title={dialogTitle}
      description={dialogDescription}
      closeDisabled={pending}
      onClose={onClose}
      {...(isReadonly
        ? {}
        : {
            onSubmit: (event) => {
              event.preventDefault();
              void handleSubmit();
            },
          })}
      footer={
        <div className="flex items-center justify-end gap-2">
          {isReadonly ? (
            <Button type="button" variant="outline" size="md" onClick={onClose}>
              关闭
            </Button>
          ) : (
            <>
              <Button type="button" variant="outline" size="md" disabled={pending} onClick={onClose}>
                取消
              </Button>
              <Button type="submit" variant="ink" size="md" disabled={pending}>
                {pending ? "保存中…" : isEdit ? "保存修改" : "创建规则"}
              </Button>
            </>
          )}
        </div>
      }
    >
      <div className="space-y-4">
        <SettingsGroup title={isReadonly ? "工作区规则信息（只读）" : "规则配置"}>
          <SettingsRow
            label="规则标题"
            control={(ids) => (
              <TextField
                {...ids}
                width="field"
                value={draft.title}
                disabled={pending || isReadonly}
                placeholder="例如：Rust 错误处理规范"
                onChange={(event) => handleTitleChange(event.target.value)}
              />
            )}
          />
          <SettingsRow
            label="规则 ID"
            control={(ids) => (
              <TextField
                {...ids}
                width="field"
                mono
                value={draft.id}
                disabled={pending || isEdit || isReadonly}
                placeholder="例如：rust-error-style"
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
                disabled={pending || isReadonly}
                placeholder="概括适用场景与约束重点"
                onChange={(event) =>
                  setDraft((prev) => ({ ...prev, description: event.target.value }))
                }
              />
            )}
          />
          <SettingsRow
            label="路径匹配"
            description="可选 glob 列表（逗号分隔），留空代表对全部会话始终生效。"
            control={(ids) => (
              <TextField
                {...ids}
                width="field"
                mono
                value={draft.pathsInput}
                disabled={pending || isReadonly}
                placeholder="例如：src/**/*.ts, docs/*.md"
                onChange={(event) =>
                  setDraft((prev) => ({ ...prev, pathsInput: event.target.value }))
                }
              />
            )}
          />
          {!isReadonly && (
            <SettingsRow
              kind="action"
              label="启用此规则"
              control={(ids) => (
                <Switch
                  {...ids}
                  checked={draft.enabled}
                  disabled={pending}
                  aria-label="启用此规则"
                  onCheckedChange={(checked) => setDraft((prev) => ({ ...prev, enabled: checked }))}
                />
              )}
            />
          )}
        </SettingsGroup>

        <div className="space-y-1.5">
          <label htmlFor={bodyId} className="block text-ui font-medium text-fg">
            规则正文（Markdown）
          </label>
          <textarea
            id={bodyId}
            rows={8}
            value={draft.body}
            readOnly={isReadonly}
            disabled={pending}
            placeholder="编写需要持续遵循的工程约定或检查清单…"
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

/** 全局规则新建/编辑与工作区只读规则查看弹窗。 */
export function RuleEditDialog({ state, ...rest }: RuleEditDialogProps) {
  if (!state) {
    return null;
  }
  const dialogKey =
    state.mode === "create"
      ? "create"
      : `${state.mode}:${state.rule.scope}:${state.rule.id}`;
  return <RuleEditDialogBody key={dialogKey} state={state} {...rest} />;
}
