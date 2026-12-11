import { Check, RefreshCw, X } from "lucide-react";
import { useRef, useState } from "react";

import { cn } from "@/lib/cn";
import { Button } from "@/lib/ui/button";
import { ModelName } from "@/shared/model-name";
import { getDistinctModelDisplayName } from "@/shared/model-metadata";
import { combineModels } from "@/shared/provider-models";
import { SearchField } from "@/lib/ui/search-field";
import { SettingsGroup, SettingsRow } from "@/shared/settings-group";
import { FieldCluster, TextField } from "@/lib/ui/text-field";

import {
  EMPTY_MODEL_OVERRIDE_INPUT,
  resolveEffectiveModelMeta,
  type ModelOverrideDraftInput,
} from "./model-overrides-draft";
import {
  ModelProbeButton,
  ModelProbeErrorRow,
  type ModelProbeState,
} from "./model-probe-state";
import { ModelOverrideButton, ModelOverrideSubRow } from "./ModelOverrideControl";
import type { ProfileDraft } from "./provider-profile-draft";

export interface ModelOverrideEditorState {
  modelId: string | null;
  revealNonce: number;
}

export interface ProviderModelsGroupProps {
  draft: ProfileDraft;
  configReady: boolean;
  editorBusy: boolean;
  syncing: boolean;
  probeStates?: Readonly<Record<string, ModelProbeState>>;
  canTestModel?: boolean;
  overrideEditor?: ModelOverrideEditorState;
  onSyncModels: () => void;
  onAddManualModel: (modelId: string) => void;
  onRemoveModel: (modelId: string) => void;
  onSelectPreferredModel: (modelId: string) => void;
  onToggleOverrideEditor: (modelId: string | null) => void;
  onChangeModelOverride: (modelId: string, nextInput: ModelOverrideDraftInput) => void;
  onTestModel?: (modelId: string) => void;
}

export function ProviderModelsGroup({
  draft,
  configReady,
  editorBusy,
  syncing,
  probeStates = {},
  canTestModel = false,
  overrideEditor = { modelId: null, revealNonce: 0 },
  onSyncModels,
  onAddManualModel,
  onRemoveModel,
  onSelectPreferredModel,
  onToggleOverrideEditor,
  onChangeModelOverride,
  onTestModel,
}: ProviderModelsGroupProps) {
  const [manualModelInput, setManualModelInput] = useState("");
  const [filterState, setFilterState] = useState<{ nonce: number; query: string }>({
    nonce: 0,
    query: "",
  });
  const overrideTriggerRefs = useRef<Map<string, HTMLButtonElement>>(new Map());

  // 提交校验定位非法模型时 revealNonce 递增，自动清空筛选词以保证目标行立即可见。
  const modelFilter = filterState.nonce === overrideEditor.revealNonce ? filterState.query : "";
  const setModelFilter = (query: string) => {
    setFilterState({ nonce: overrideEditor.revealNonce, query });
  };

  const combinedDraftModels = combineModels(draft.syncedModels, draft.customModels);
  const trimmedFilter = modelFilter.trim();
  const normalizedFilter = trimmedFilter.toLowerCase();
  const filteredDraftModels = normalizedFilter
    ? combinedDraftModels.filter((item) => {
        if (item.id.toLowerCase().includes(normalizedFilter)) return true;
        const effectiveDisplayName = resolveEffectiveModelMeta(
          draft.resolvedModels[item.id],
          draft.baseModelOverrides[item.id],
          draft.modelOverrideInputs[item.id],
        ).displayName;
        return effectiveDisplayName?.toLowerCase().includes(normalizedFilter) ?? false;
      })
    : combinedDraftModels;

  function handleAddManual() {
    const trimmed = manualModelInput.trim();
    if (!trimmed) return;
    onAddManualModel(trimmed);
    setManualModelInput("");
  }

  return (
    <SettingsGroup
      title="可用模型"
      action={
        draft.supportsModelListing ? (
          <Button
            variant="plain"
            size="sm"
            className="px-2"
            disabled={!configReady || editorBusy || draft.baseUrl.trim() === ""}
            onClick={onSyncModels}
          >
            <RefreshCw
              size={13}
              strokeWidth={1.6}
              aria-hidden
              className={syncing ? "animate-breathe" : undefined}
            />
            <span>{syncing ? "同步中…" : "同步模型"}</span>
          </Button>
        ) : undefined
      }
    >
      {!draft.supportsModelListing && (
        <div className="px-4 py-2.5 text-meta text-fg-secondary">
          该服务商未提供模型列表接口，已预置常用模型，可手动补充
        </div>
      )}

      <SettingsRow
        label="手动添加模型"
        control={(ids) => (
          <FieldCluster>
            <TextField
              {...ids}
              width="fill"
              mono
              value={manualModelInput}
              disabled={!configReady || editorBusy}
              onChange={(event) => setManualModelInput(event.target.value)}
              onKeyDown={(event) => {
                if (event.key === "Enter" && !event.nativeEvent.isComposing) {
                  event.preventDefault();
                  handleAddManual();
                }
              }}
              placeholder="输入模型 ID"
            />
            <Button
              variant="outline"
              size="md"
              className="shrink-0"
              disabled={!configReady || editorBusy || manualModelInput.trim() === ""}
              onClick={handleAddManual}
            >
              添加
            </Button>
          </FieldCluster>
        )}
      />

      <div className="space-y-2.5 p-4">
        <div className="flex items-center justify-between gap-2">
          <SearchField
            value={modelFilter}
            onValueChange={setModelFilter}
            aria-label="筛选可用模型"
            clearLabel="清空模型筛选"
            placeholder="搜索模型…"
            disabled={combinedDraftModels.length === 0}
            size="sm"
            surface="canvas"
            preventEnterSubmit
          />
          <span className="shrink-0 text-meta text-fg-secondary tabular-nums">
            {trimmedFilter
              ? `${filteredDraftModels.length} / ${combinedDraftModels.length}`
              : `${combinedDraftModels.length} 个模型`}
          </span>
        </div>

        {combinedDraftModels.length === 0 ? (
          <p className="py-2 text-center text-meta text-fg-secondary">
            {draft.supportsModelListing
              ? "暂无可用模型，可点击右上角同步或手动添加"
              : "暂无可用模型，可在上方手动添加"}
          </p>
        ) : filteredDraftModels.length === 0 ? (
          <p className="py-2 text-center text-meta text-fg-secondary">
            无匹配“{trimmedFilter}”的模型
          </p>
        ) : (
          <ul
            aria-label="模型列表"
            className="max-h-[240px] divide-y divide-hairline overflow-y-auto rounded-sm border border-hairline bg-surface-canvas"
          >
            {filteredDraftModels.map((entry) => {
              const isPreferred = draft.preferredModel === entry.id;
              const probe = probeStates[entry.id];
              const overrideInput =
                draft.modelOverrideInputs[entry.id] ?? EMPTY_MODEL_OVERRIDE_INPUT;
              const resolvedMeta = draft.resolvedModels[entry.id];
              const preview = resolveEffectiveModelMeta(
                resolvedMeta,
                draft.baseModelOverrides[entry.id],
                overrideInput,
              );
              const distinctDisplayName = getDistinctModelDisplayName(
                entry.id,
                preview.displayName,
              );
              const isOverrideOpen = overrideEditor.modelId === entry.id;
              return (
                <li key={entry.id} className={isPreferred ? "bg-fill-selected" : undefined}>
                  <div
                    className={cn(
                      "relative isolate flex items-center justify-between gap-1.5 pr-1.5 text-ui transition-colors duration-140 ease-apple",
                      !isPreferred && "hover:bg-fill-hover",
                    )}
                  >
                    <button
                      type="button"
                      onClick={() => onSelectPreferredModel(entry.id)}
                      className={cn(
                        "flex min-w-0 flex-1 items-center gap-2 py-2 pr-1.5 pl-3 text-left transition-colors duration-140 ease-apple focus-visible:outline-none",
                        "after:absolute after:inset-0",
                        "focus-visible:after:ring-2 focus-visible:after:ring-inset focus-visible:after:ring-accent",
                        isPreferred ? "font-medium text-fg" : "text-fg",
                      )}
                    >
                      <span className="flex size-3.5 shrink-0 items-center justify-center">
                        {isPreferred && <Check size={14} strokeWidth={1.8} aria-hidden />}
                      </span>
                      <span className="flex min-w-0 flex-1 items-center gap-1.5">
                        <ModelName model={entry.id} selected={isPreferred} />
                        {distinctDisplayName && (
                          <span
                            title={distinctDisplayName}
                            className="min-w-0 truncate text-meta text-fg-secondary"
                          >
                            {distinctDisplayName}
                          </span>
                        )}
                        {!entry.synced && entry.custom && (
                          <span className="shrink-0 text-meta text-fg-secondary">自定义</span>
                        )}
                      </span>
                    </button>

                    <div className="relative z-10 flex shrink-0 items-center gap-0.5">
                      <ModelOverrideButton
                        buttonRef={(node) => {
                          if (node) {
                            overrideTriggerRefs.current.set(entry.id, node);
                          } else {
                            overrideTriggerRefs.current.delete(entry.id);
                          }
                        }}
                        modelId={entry.id}
                        preview={preview}
                        expanded={isOverrideOpen}
                        disabled={!configReady || editorBusy}
                        onToggle={() => onToggleOverrideEditor(isOverrideOpen ? null : entry.id)}
                      />
                      {onTestModel && (
                        <ModelProbeButton
                          modelId={entry.id}
                          probe={probe}
                          disabled={!configReady || editorBusy || !canTestModel}
                          onTest={() => onTestModel(entry.id)}
                        />
                      )}
                      <Button
                        variant="plain"
                        size="icon-sm"
                        aria-label={`移除模型 ${entry.id}`}
                        title="移除模型"
                        className="text-fg-secondary hover:text-danger"
                        disabled={editorBusy}
                        onClick={() => onRemoveModel(entry.id)}
                      >
                        <X size={13} strokeWidth={1.6} aria-hidden />
                      </Button>
                    </div>
                  </div>
                  {isOverrideOpen && (
                    <ModelOverrideSubRow
                      modelId={entry.id}
                      overrideInput={overrideInput}
                      {...(resolvedMeta ? { resolvedMeta } : {})}
                      errorMessage={preview.errorMessage}
                      revealNonce={overrideEditor.revealNonce}
                      disabled={!configReady || editorBusy}
                      onChange={(nextInput) => onChangeModelOverride(entry.id, nextInput)}
                      onClose={() => {
                        onToggleOverrideEditor(null);
                        overrideTriggerRefs.current.get(entry.id)?.focus();
                      }}
                    />
                  )}
                  {probe?.status === "error" && (
                    <ModelProbeErrorRow message={probe.message} indentClass="pl-8" />
                  )}
                </li>
              );
            })}
          </ul>
        )}
      </div>
    </SettingsGroup>
  );
}
