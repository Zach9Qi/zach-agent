import { useId, useRef, useState } from "react";
import Plus from "~icons/lucide/plus";
import Trash2 from "~icons/lucide/trash-2";

import { Button } from "@/lib/ui/button";
import { Dialog } from "@/lib/ui/dialog";
import { Switch } from "@/lib/ui/switch";
import { TextField } from "@/lib/ui/text-field";
import { SettingsGroup, SettingsRow } from "@/shared/settings-group";
import type { IpcError } from "@/types/ipc-common";
import type { PromptAssetSaveInput, TemplateSummaryDto } from "@/types/ipc-prompts";

import {
  buildSaveTemplateInput,
  buildTemplatePreviewText,
  createEditTemplateDraft,
  createEmptyTemplateArgDraft,
  createTemplateDraft,
  generateTemplateSlug,
  type TemplateArgDraft,
  type TemplateDraft,
} from "./template-skill-draft";

export type TemplateDialogState =
  | { mode: "create" }
  | { mode: "edit"; template: TemplateSummaryDto }
  | { mode: "readonly"; template: TemplateSummaryDto };

export interface TemplateEditDialogProps {
  state: TemplateDialogState | null;
  templates: readonly TemplateSummaryDto[];
  pending: boolean;
  error: IpcError | null;
  onClose: () => void;
  onSave: (input: PromptAssetSaveInput) => Promise<boolean>;
}

function TemplateEditDialogBody({
  state,
  templates,
  pending,
  error,
  onClose,
  onSave,
}: Omit<TemplateEditDialogProps, "state"> & { state: TemplateDialogState }) {
  const bodyId = useId();
  const sampleInputId = useId();
  const baseArgId = useId();
  const argSeqRef = useRef(1);

  const [draft, setDraft] = useState<TemplateDraft>(() =>
    state.mode === "create"
      ? createTemplateDraft(templates)
      : createEditTemplateDraft(state.template),
  );
  const [sampleInput, setSampleInput] = useState("src/main.ts");
  const [sampleArgValues, setSampleArgValues] = useState<Record<string, string>>({});
  const [validationError, setValidationError] = useState<string | null>(null);

  const isReadonly = state.mode === "readonly";
  const isEdit = state.mode === "edit";
  const existingGlobalIds = templates
    .filter((item) => item.scope === "global")
    .map((item) => item.id);

  const dialogTitle =
    state.mode === "create"
      ? "新建快捷模板"
      : isReadonly
        ? `查看工作区快捷模板「${state.template.title}」`
        : `编辑快捷模板「${state.template.title}」`;

  const dialogDescription = isReadonly
    ? `来自受信任工作区（${state.template.sourcePath}），由仓库文件维护，不可在设置中修改。`
    : "快捷模板保存在全局 templates/ 目录，可在对话输入舱输入 /模板ID 展开为用户消息。";

  const handleTitleChange = (value: string) => {
    setValidationError(null);
    setDraft((prev) => {
      if (isEdit || isReadonly || prev.idTouched) {
        return { ...prev, title: value };
      }
      return {
        ...prev,
        title: value,
        id: generateTemplateSlug(value, existingGlobalIds),
      };
    });
  };

  const handleAddArg = () => {
    setValidationError(null);
    const nextSeq = argSeqRef.current++;
    setDraft((prev) => ({
      ...prev,
      args: [...prev.args, createEmptyTemplateArgDraft(nextSeq)],
    }));
  };

  const updateArg = (key: string, patch: Partial<TemplateArgDraft>) => {
    setValidationError(null);
    setDraft((prev) => ({
      ...prev,
      args: prev.args.map((arg) => (arg.key === key ? { ...arg, ...patch } : arg)),
    }));
  };

  const removeArg = (key: string) => {
    setValidationError(null);
    setDraft((prev) => ({
      ...prev,
      args: prev.args.filter((arg) => arg.key !== key),
    }));
  };

  const handleSubmit = async () => {
    if (isReadonly) {
      onClose();
      return;
    }
    const built = buildSaveTemplateInput(draft, !isEdit, existingGlobalIds);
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
  const previewText = buildTemplatePreviewText(draft.body, draft.args, sampleInput, sampleArgValues);
  const namedPreviewArgs = draft.args.filter((arg) => arg.name.trim() !== "");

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
        <div className="space-y-2.5">
          {displayError && (
            <div role="alert" className="rounded-sm bg-danger-soft px-3 py-2 text-ui text-danger">
              {displayError}
            </div>
          )}
          <div className="flex items-center justify-end gap-2">
            {isReadonly ? (
              <Button type="button" variant="outline" size="md" onClick={onClose}>
                关闭
              </Button>
            ) : (
              <>
                <Button
                  type="button"
                  variant="outline"
                  size="md"
                  disabled={pending}
                  onClick={onClose}
                >
                  取消
                </Button>
                <Button type="submit" variant="ink" size="md" disabled={pending}>
                  {pending ? "保存中…" : isEdit ? "保存修改" : "创建模板"}
                </Button>
              </>
            )}
          </div>
        </div>
      }
    >
      <div className="space-y-4">
        <SettingsGroup title={isReadonly ? "快捷模板信息（只读）" : "基础配置"}>
          <SettingsRow
            label="模板标题"
            control={(ids) => (
              <TextField
                {...ids}
                width="field"
                value={draft.title}
                disabled={pending || isReadonly}
                placeholder="例如：代码安全审查"
                onChange={(event) => handleTitleChange(event.target.value)}
              />
            )}
          />
          <SettingsRow
            label="模板 ID"
            description="用于斜杠命令 /ID，创建后不可更改。"
            control={(ids) => (
              <TextField
                {...ids}
                width="field"
                mono
                value={draft.id}
                disabled={pending || isEdit || isReadonly}
                placeholder="例如：security-review"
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
                placeholder="概括适用场景与输入要求"
                onChange={(event) =>
                  setDraft((prev) => ({ ...prev, description: event.target.value }))
                }
              />
            )}
          />
        </SettingsGroup>

        <SettingsGroup
          title="具名参数（可选）"
          {...(!isReadonly
            ? {
                action: (
                  <Button
                    type="button"
                    variant="outline"
                    size="md"
                    disabled={pending}
                    onClick={handleAddArg}
                  >
                    <Plus className="h-3.5 w-3.5" aria-hidden="true" />
                    添加参数
                  </Button>
                ),
              }
            : {})}
        >
          {draft.args.length === 0 ? (
            <div className="px-4 py-3 text-meta text-fg-secondary">
              未声明具名参数；模板正文可直接使用 {"{{input}}"} 与 {"{{date}}"}。
            </div>
          ) : (
            <ul aria-label="模板参数列表" className="divide-y divide-hairline">
              {draft.args.map((arg, index) => (
                <li key={arg.key} className="space-y-2 px-4 py-3">
                  <div className="grid grid-cols-1 gap-2 sm:grid-cols-3">
                    <div className="space-y-1">
                      <label
                        htmlFor={`${baseArgId}-${arg.key}-name`}
                        className="block text-meta text-fg-secondary"
                      >
                        变量名（{index + 1}）
                      </label>
                      <TextField
                        id={`${baseArgId}-${arg.key}-name`}
                        width="fill"
                        mono
                        value={arg.name}
                        disabled={pending || isReadonly}
                        placeholder="如 scope"
                        onChange={(event) => updateArg(arg.key, { name: event.target.value })}
                      />
                    </div>
                    <div className="space-y-1">
                      <label
                        htmlFor={`${baseArgId}-${arg.key}-label`}
                        className="block text-meta text-fg-secondary"
                      >
                        显示标签
                      </label>
                      <TextField
                        id={`${baseArgId}-${arg.key}-label`}
                        width="fill"
                        value={arg.label}
                        disabled={pending || isReadonly}
                        placeholder="如 审查范围"
                        onChange={(event) => updateArg(arg.key, { label: event.target.value })}
                      />
                    </div>
                    <div className="space-y-1">
                      <label
                        htmlFor={`${baseArgId}-${arg.key}-default`}
                        className="block text-meta text-fg-secondary"
                      >
                        默认值
                      </label>
                      <TextField
                        id={`${baseArgId}-${arg.key}-default`}
                        width="fill"
                        value={arg.defaultValue}
                        disabled={pending || isReadonly}
                        placeholder="可选默认值"
                        onChange={(event) =>
                          updateArg(arg.key, { defaultValue: event.target.value })
                        }
                      />
                    </div>
                  </div>
                  <div className="flex items-center justify-between gap-2">
                    <label className="inline-flex items-center gap-2 text-meta text-fg-secondary">
                      <Switch
                        checked={arg.required}
                        disabled={pending || isReadonly}
                        aria-label={`参数 ${arg.name || index + 1} 必填`}
                        onCheckedChange={(checked) => updateArg(arg.key, { required: checked })}
                      />
                      <span>必填参数</span>
                    </label>
                    {!isReadonly && (
                      <Button
                        type="button"
                        variant="plain"
                        size="icon-md"
                        disabled={pending}
                        aria-label={`移除参数 ${arg.name || index + 1}`}
                        onClick={() => removeArg(arg.key)}
                      >
                        <Trash2 className="h-3.5 w-3.5 text-fg-tertiary" aria-hidden="true" />
                      </Button>
                    )}
                  </div>
                </li>
              ))}
            </ul>
          )}
        </SettingsGroup>

        <div className="space-y-1.5">
          <label htmlFor={bodyId} className="block text-ui font-medium text-fg">
            模板正文（Markdown）
          </label>
          <textarea
            id={bodyId}
            rows={5}
            value={draft.body}
            readOnly={isReadonly}
            disabled={pending}
            placeholder="例如：请于 {{date}} 围绕 {{scope}} 审查以下目标：{{input}}"
            onChange={(event) => {
              setValidationError(null);
              setDraft((prev) => ({ ...prev, body: event.target.value }));
            }}
            className="w-full rounded-sm border border-border-strong bg-surface-canvas px-2.5 py-2 font-mono text-meta text-fg placeholder:text-fg-tertiary transition-colors duration-140 ease-apple focus-visible:border-accent focus-visible:ring-1 focus-visible:ring-accent focus-visible:outline-none disabled:pointer-events-none disabled:opacity-50"
          />
          <p className="text-meta text-fg-secondary">
            支持 {"{{input}}"}、{"{{date}}"} 与 {"{{参数名}}"}，采用单遍防注入展开。
          </p>
        </div>

        <SettingsGroup title="单遍展开即时预览">
          <div className="space-y-2.5 px-4 py-3">
            <div className="grid grid-cols-1 gap-2 sm:grid-cols-2">
              <div className="space-y-1">
                <label htmlFor={sampleInputId} className="block text-meta text-fg-secondary">
                  示例 {"{{input}}"}
                </label>
                <TextField
                  id={sampleInputId}
                  width="fill"
                  value={sampleInput}
                  onChange={(event) => setSampleInput(event.target.value)}
                />
              </div>
              {namedPreviewArgs.map((arg) => {
                const argName = arg.name.trim();
                const argPreviewId = `${sampleInputId}-arg-${arg.key}`;
                return (
                  <div key={arg.key} className="space-y-1">
                    <label htmlFor={argPreviewId} className="block text-meta text-fg-secondary">
                      示例 {`{{${argName}}}`}
                    </label>
                    <TextField
                      id={argPreviewId}
                      width="fill"
                      value={sampleArgValues[argName] ?? ""}
                      placeholder={arg.defaultValue ? `默认：${arg.defaultValue}` : `输入 ${argName}`}
                      onChange={(event) =>
                        setSampleArgValues((prev) => ({ ...prev, [argName]: event.target.value }))
                      }
                    />
                  </div>
                );
              })}
            </div>
            <pre
              aria-label="模板展开预览结果"
              className="max-h-32 overflow-y-auto whitespace-pre-wrap break-words rounded-sm border border-hairline bg-surface-subtle px-3 py-2 font-mono text-meta text-fg"
            >
              {previewText || "（填写模板正文后将在此实时展示单遍展开结果）"}
            </pre>
          </div>
        </SettingsGroup>
      </div>
    </Dialog>
  );
}

/** 快捷模板新建/编辑与工作区只读查看弹窗（含单遍展开即时预览）。 */
export function TemplateEditDialog({ state, ...rest }: TemplateEditDialogProps) {
  if (!state) {
    return null;
  }
  const dialogKey =
    state.mode === "create"
      ? "create"
      : `${state.mode}:${state.template.scope}:${state.template.id}`;
  return <TemplateEditDialogBody key={dialogKey} state={state} {...rest} />;
}
