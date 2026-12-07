import { Check, RefreshCw, Search, X } from "lucide-react";
import { useState } from "react";

import { Button } from "@/lib/ui/button";
import { SettingsGroup, SettingsRow } from "@/lib/ui/settings-group";

import { ModelProbeButton, type ModelProbeState } from "./model-probe-state";
import { combineModels, type ProfileDraft } from "./provider-profile-draft";

export interface ProviderModelsGroupProps {
  draft: ProfileDraft;
  configReady: boolean;
  editorBusy: boolean;
  syncing: boolean;
  probeStates?: Readonly<Record<string, ModelProbeState>>;
  canTestModel?: boolean;
  onSyncModels: () => void;
  onAddManualModel: (modelId: string) => void;
  onRemoveModel: (modelId: string) => void;
  onSelectPreferredModel: (modelId: string) => void;
  onTestModel?: (modelId: string) => void;
}

export function ProviderModelsGroup({
  draft,
  configReady,
  editorBusy,
  syncing,
  probeStates = {},
  canTestModel = false,
  onSyncModels,
  onAddManualModel,
  onRemoveModel,
  onSelectPreferredModel,
  onTestModel,
}: ProviderModelsGroupProps) {
  const [manualModelInput, setManualModelInput] = useState("");
  const [modelFilter, setModelFilter] = useState("");

  const combinedDraftModels = combineModels(draft.syncedModels, draft.customModels);
  const trimmedFilter = modelFilter.trim();
  const normalizedFilter = trimmedFilter.toLowerCase();
  const filteredDraftModels = normalizedFilter
    ? combinedDraftModels.filter((item) => item.id.toLowerCase().includes(normalizedFilter))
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
            className="h-7 gap-1 px-2 text-meta"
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
          <div className="flex items-center gap-1.5">
            <input
              {...ids}
              type="text"
              value={manualModelInput}
              disabled={!configReady || editorBusy}
              onChange={(event) => setManualModelInput(event.target.value)}
              onKeyDown={(event) => {
                if (event.key === "Enter") {
                  event.preventDefault();
                  handleAddManual();
                }
              }}
              placeholder="输入模型 ID"
              className="h-8 w-44 rounded-sm border border-border-strong bg-surface-canvas px-2.5 font-mono text-meta text-fg placeholder:text-fg-tertiary focus-visible:ring-2 focus-visible:ring-accent focus-visible:outline-none disabled:pointer-events-none disabled:opacity-50"
            />
            <Button
              variant="outline"
              className="h-8 px-3"
              disabled={!configReady || editorBusy || manualModelInput.trim() === ""}
              onClick={handleAddManual}
            >
              添加
            </Button>
          </div>
        )}
      />

      <div className="space-y-2.5 px-4 py-3">
        <div className="flex items-center justify-between gap-2">
          <div className="relative flex min-w-0 flex-1 items-center">
            <Search
              size={13}
              strokeWidth={1.6}
              aria-hidden
              className="pointer-events-none absolute left-2.5 text-fg-secondary"
            />
            <input
              type="text"
              role="searchbox"
              aria-label="筛选可用模型"
              value={modelFilter}
              disabled={combinedDraftModels.length === 0}
              onChange={(event) => setModelFilter(event.target.value)}
              onKeyDown={(event) => {
                if (event.key === "Enter") {
                  event.preventDefault();
                } else if (event.key === "Escape" && modelFilter !== "") {
                  event.preventDefault();
                  event.stopPropagation();
                  setModelFilter("");
                }
              }}
              placeholder="搜索模型…"
              className="h-7 w-full rounded-sm border border-hairline bg-surface-canvas pr-6 pl-7 text-meta text-fg placeholder:text-fg-tertiary transition-colors duration-140 ease-apple hover:border-border-strong focus-visible:ring-2 focus-visible:ring-accent focus-visible:outline-none disabled:pointer-events-none disabled:opacity-50"
            />
            {modelFilter !== "" && (
              <Button
                variant="plain"
                aria-label="清空模型筛选"
                className="absolute right-1 size-5 rounded-xs"
                onClick={() => setModelFilter("")}
              >
                <X size={12} strokeWidth={1.6} aria-hidden />
              </Button>
            )}
          </div>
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
              return (
                <li key={entry.id}>
                  <div className="flex items-center justify-between gap-1.5 px-2 py-1.5 text-ui">
                    <button
                      type="button"
                      onClick={() => onSelectPreferredModel(entry.id)}
                      className={`flex min-w-0 flex-1 items-center gap-2 rounded-xs px-1.5 py-0.5 text-left transition-colors duration-140 ease-apple hover:bg-fill-hover focus-visible:ring-2 focus-visible:ring-accent focus-visible:outline-none ${
                        isPreferred ? "font-medium text-fg" : "text-fg-secondary"
                      }`}
                    >
                      <span className="flex size-3.5 shrink-0 items-center justify-center">
                        {isPreferred && <Check size={14} strokeWidth={1.6} aria-hidden />}
                      </span>
                      <span className="truncate font-mono text-meta">{entry.id}</span>
                      {!entry.synced && entry.custom && (
                        <span className="shrink-0 text-meta text-fg-secondary">自定义</span>
                      )}
                    </button>

                    <div className="flex shrink-0 items-center gap-0.5">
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
                        aria-label={`移除模型 ${entry.id}`}
                        title="移除模型"
                        className="size-6 rounded-xs text-fg-secondary hover:text-danger"
                        disabled={editorBusy}
                        onClick={() => onRemoveModel(entry.id)}
                      >
                        <X size={13} strokeWidth={1.6} aria-hidden />
                      </Button>
                    </div>
                  </div>
                  {probe?.status === "error" && (
                    <div
                      role="alert"
                      className="px-3 pb-2 pl-8 text-meta text-danger break-words"
                    >
                      {probe.message}
                    </div>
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
