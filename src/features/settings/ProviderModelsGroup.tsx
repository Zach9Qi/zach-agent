import { Check, RefreshCw, X } from "lucide-react";
import { useState } from "react";

import { Button } from "@/lib/ui/button";
import { SettingsGroup, SettingsRow } from "@/lib/ui/settings-group";

import { combineModels, type ProfileDraft } from "./provider-profile-draft";

export interface ProviderModelsGroupProps {
  draft: ProfileDraft;
  configReady: boolean;
  editorBusy: boolean;
  syncing: boolean;
  onSyncModels: () => void;
  onAddManualModel: (modelId: string) => void;
  onRemoveModel: (modelId: string) => void;
  onSelectPreferredModel: (modelId: string) => void;
}

export function ProviderModelsGroup({
  draft,
  configReady,
  editorBusy,
  syncing,
  onSyncModels,
  onAddManualModel,
  onRemoveModel,
  onSelectPreferredModel,
}: ProviderModelsGroupProps) {
  const [manualModelInput, setManualModelInput] = useState("");
  const [modelFilter, setModelFilter] = useState("");

  const combinedDraftModels = combineModels(draft.syncedModels, draft.customModels);
  const normalizedFilter = modelFilter.trim().toLowerCase();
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
    <SettingsGroup title="可用模型">
      {draft.supportsModelListing ? (
        <SettingsRow
          kind="action"
          label="同步可用模型"
          description="调用远端模型列表接口自动同步；重新同步不会覆盖已手动添加的模型"
          control={(ids) => (
            <Button
              {...ids}
              variant="outline"
              className="h-8 gap-1.5 px-3"
              disabled={!configReady || editorBusy || draft.baseUrl.trim() === ""}
              onClick={onSyncModels}
            >
              <RefreshCw size={14} strokeWidth={1.6} aria-hidden />
              <span>{syncing ? "同步中..." : "同步模型"}</span>
            </Button>
          )}
        />
      ) : (
        <div className="px-4 py-3 text-ui text-fg-secondary">
          该服务商未提供模型列表接口，已预置常用模型，可手动添加
        </div>
      )}

      <SettingsRow
        label="手动添加模型"
        description="补充远端未返回的自定义模型标识"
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
              placeholder="例如：claude-sonnet-4-5"
              className="h-8 w-44 rounded-sm border border-border-strong bg-surface-canvas px-2.5 text-ui text-fg placeholder:text-fg-tertiary focus-visible:ring-2 focus-visible:ring-accent focus-visible:outline-none disabled:pointer-events-none disabled:opacity-50"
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

      <div className="space-y-2 px-4 py-3">
        <div className="flex flex-wrap items-center justify-between gap-2">
          <span className="text-ui text-fg">可用模型列表（{combinedDraftModels.length}）</span>
          {combinedDraftModels.length > 0 && (
            <input
              type="search"
              aria-label="筛选可用模型"
              value={modelFilter}
              onChange={(event) => setModelFilter(event.target.value)}
              onKeyDown={(event) => {
                if (event.key === "Enter") {
                  event.preventDefault();
                }
              }}
              placeholder="关键字筛选..."
              className="h-7 w-44 rounded-sm border border-border-strong bg-surface-canvas px-2 text-meta text-fg placeholder:text-fg-tertiary focus-visible:ring-2 focus-visible:ring-accent focus-visible:outline-none"
            />
          )}
        </div>

        {combinedDraftModels.length === 0 ? (
          <p className="text-meta text-fg-secondary">
            {draft.supportsModelListing
              ? "尚未配置可用模型，请点击上方“同步模型”或手动添加模型标识。"
              : "尚未配置可用模型，请通过上方“手动添加模型”补充模型标识。"}
          </p>
        ) : filteredDraftModels.length === 0 ? (
          <p className="text-meta text-fg-secondary">无匹配“{modelFilter}”的模型。</p>
        ) : (
          <ul
            aria-label="模型列表"
            className="max-h-[160px] divide-y divide-hairline overflow-y-auto rounded-sm bg-surface-canvas"
          >
            {filteredDraftModels.map((entry) => {
              const isPreferred = draft.preferredModel === entry.id;
              const sourceLabel =
                entry.synced && entry.custom
                  ? "同步 · 自定义"
                  : entry.synced
                    ? "同步"
                    : "自定义";
              return (
                <li
                  key={entry.id}
                  className="flex items-center justify-between gap-2 px-3 py-1.5 text-ui"
                >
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
                    <span className="shrink-0 text-meta text-fg-secondary">{sourceLabel}</span>
                  </button>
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
                </li>
              );
            })}
          </ul>
        )}
      </div>
    </SettingsGroup>
  );
}
