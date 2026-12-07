import { Check, ChevronDown, Pencil, RefreshCw, Search, Trash2, X } from "lucide-react";
import { useId, useState } from "react";

import { cn } from "@/lib/cn";
import { Button } from "@/lib/ui/button";
import { ProviderIconTile } from "@/lib/ui/provider-icon";
import type { ProviderProfileDto } from "@/types/ipc-provider";

import { ModelProbeButton, type ModelProbeState } from "./model-probe-state";
import { combineModels, formatCustomHost } from "./provider-profile-draft";

export interface ProviderPlazaCardProps {
  profile: ProviderProfileDto;
  isCurrent: boolean;
  activeModel: string | null;
  expanded: boolean;
  configReady: boolean;
  listBusy: boolean;
  refreshing: boolean;
  probeStates: Readonly<Record<string, ModelProbeState>>;
  canTestModel: boolean;
  onToggleExpand: () => void;
  onRefresh: () => void;
  onEdit: () => void;
  onDelete: () => void;
  onSelectModel: (modelId: string) => void;
  onTestModel: (modelId: string) => void;
}

export function ProviderPlazaCard({
  profile,
  isCurrent,
  activeModel,
  expanded,
  configReady,
  listBusy,
  refreshing,
  probeStates,
  canTestModel,
  onToggleExpand,
  onRefresh,
  onEdit,
  onDelete,
  onSelectModel,
  onTestModel,
}: ProviderPlazaCardProps) {
  const [modelQuery, setModelQuery] = useState("");
  const panelId = useId();

  const models = combineModels(profile.syncedModels, profile.customModels);
  const trimmedQuery = modelQuery.trim();
  const normalizedQuery = trimmedQuery.toLowerCase();
  const filteredModels = normalizedQuery
    ? models.filter((entry) => entry.id.toLowerCase().includes(normalizedQuery))
    : models;

  const metaParts: string[] = [];
  if (isCurrent && activeModel) {
    metaParts.push(activeModel);
  }
  metaParts.push(`${models.length} 个模型`);
  if (profile.preset === "custom" && profile.baseUrl) {
    metaParts.push(formatCustomHost(profile.baseUrl));
  }

  return (
    <article
      aria-label={profile.name}
      data-provider-card={profile.id}
      className="rounded-md border border-hairline bg-surface-subtle"
    >
      <div className="flex items-center gap-2 pr-2.5">
        <button
          type="button"
          aria-expanded={expanded}
          aria-controls={panelId}
          onClick={onToggleExpand}
          className={cn(
            "flex min-w-0 flex-1 items-center gap-3 px-3.5 py-3 text-left transition-colors duration-140 ease-apple hover:bg-fill-hover focus-visible:ring-2 focus-visible:ring-accent focus-visible:outline-none",
            expanded ? "rounded-tl-md" : "rounded-l-md",
          )}
        >
          <ProviderIconTile preset={profile.preset} />
          <div className="min-w-0 flex-1">
            <div className="flex flex-wrap items-center gap-1.5">
              <span className="truncate text-ui font-medium text-fg">{profile.name}</span>
              {isCurrent && (
                <span className="rounded-xs bg-fill-selected px-1.5 py-0.5 text-meta font-medium text-fg">
                  使用中
                </span>
              )}
              {!profile.apiKeyConfigured && (
                <span className="text-meta text-warning">未配密钥</span>
              )}
            </div>
            <p className="mt-0.5 truncate text-meta text-fg-secondary">{metaParts.join(" · ")}</p>
          </div>
        </button>

        <div className="flex shrink-0 items-center gap-0.5">
          {profile.supportsModelListing && (
            <Button
              variant="plain"
              aria-label={`刷新 ${profile.name} 模型列表`}
              title={refreshing ? "正在刷新模型…" : "刷新模型列表"}
              className="size-7 text-fg-secondary hover:text-fg"
              disabled={!configReady || listBusy || refreshing}
              onClick={onRefresh}
            >
              <RefreshCw
                size={14}
                strokeWidth={1.6}
                aria-hidden
                className={refreshing ? "animate-breathe" : undefined}
              />
            </Button>
          )}
          <Button
            variant="plain"
            aria-label={`编辑 ${profile.name}`}
            title="编辑配置"
            className="size-7 text-fg-secondary hover:text-fg"
            disabled={!configReady || listBusy}
            onClick={onEdit}
          >
            <Pencil size={14} strokeWidth={1.6} aria-hidden />
          </Button>
          <Button
            variant="plain"
            aria-label={`删除 ${profile.name}`}
            title="删除服务商"
            className="size-7 text-fg-secondary hover:text-danger"
            disabled={!configReady || listBusy}
            onClick={onDelete}
          >
            <Trash2 size={14} strokeWidth={1.6} aria-hidden />
          </Button>
          <Button
            variant="plain"
            aria-label={expanded ? `收起 ${profile.name} 模型列表` : `展开 ${profile.name} 模型列表`}
            aria-expanded={expanded}
            aria-controls={panelId}
            className="size-7 text-fg-secondary hover:text-fg"
            onClick={onToggleExpand}
          >
            <ChevronDown
              size={14}
              strokeWidth={1.6}
              aria-hidden
              className={cn(
                "transition-transform duration-180 ease-apple",
                expanded && "rotate-180",
              )}
            />
          </Button>
        </div>
      </div>

      {expanded && (
        <div
          id={panelId}
          className="rounded-b-md border-t border-hairline bg-surface-canvas"
        >
          {models.length === 0 ? (
            <div className="flex items-center justify-between gap-3 px-4 py-3">
              <span className="text-meta text-fg-secondary">暂无可用模型</span>
              {profile.supportsModelListing && profile.apiKeyConfigured ? (
                <Button
                  variant="outline"
                  className="h-7 gap-1 px-2.5 text-meta"
                  disabled={!configReady || listBusy || refreshing}
                  onClick={onRefresh}
                >
                  <RefreshCw size={12} strokeWidth={1.6} aria-hidden />
                  <span>{refreshing ? "同步中…" : "同步模型"}</span>
                </Button>
              ) : (
                <Button
                  variant="outline"
                  className="h-7 px-2.5 text-meta"
                  disabled={!configReady || listBusy}
                  onClick={onEdit}
                >
                  去配置
                </Button>
              )}
            </div>
          ) : (
            <>
              <div className="flex items-center justify-between gap-2.5 border-b border-hairline px-3 py-2">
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
                    aria-label={`搜索 ${profile.name} 模型`}
                    value={modelQuery}
                    onChange={(event) => setModelQuery(event.target.value)}
                    onKeyDown={(event) => {
                      if (event.key === "Escape" && modelQuery !== "") {
                        event.preventDefault();
                        event.stopPropagation();
                        setModelQuery("");
                      }
                    }}
                    placeholder="搜索模型…"
                    className="h-7 w-full rounded-sm border border-hairline bg-surface-subtle pr-7 pl-7 text-meta text-fg placeholder:text-fg-tertiary transition-colors duration-140 ease-apple hover:border-border-strong focus-visible:ring-2 focus-visible:ring-accent focus-visible:outline-none"
                  />
                  {modelQuery !== "" && (
                    <Button
                      variant="plain"
                      aria-label={`清空 ${profile.name} 模型搜索`}
                      className="absolute right-1 size-5 rounded-xs"
                      onClick={() => setModelQuery("")}
                    >
                      <X size={12} strokeWidth={1.6} aria-hidden />
                    </Button>
                  )}
                </div>
                <span className="shrink-0 text-meta text-fg-secondary tabular-nums">
                  {trimmedQuery
                    ? `${filteredModels.length} / ${models.length}`
                    : `${models.length} 个模型`}
                </span>
              </div>

              {filteredModels.length === 0 ? (
                <div className="flex items-center justify-center gap-2 px-4 py-4 text-meta text-fg-secondary">
                  <span>未找到匹配“{trimmedQuery}”的模型</span>
                  <Button
                    variant="plain"
                    className="h-6 px-2 text-meta"
                    onClick={() => setModelQuery("")}
                  >
                    清空筛选
                  </Button>
                </div>
              ) : (
                <ul
                  aria-label={`${profile.name} 模型列表`}
                  className="max-h-[260px] divide-y divide-hairline overflow-y-auto"
                >
                  {filteredModels.map((entry) => {
                    const isSelected = isCurrent && activeModel === entry.id;
                    const probe = probeStates[entry.id];
                    return (
                      <li key={entry.id}>
                        <div className="flex items-center justify-between gap-2 px-2 py-1.5">
                          <button
                            type="button"
                            disabled={!configReady || listBusy}
                            onClick={() => onSelectModel(entry.id)}
                            className={cn(
                              "flex min-w-0 flex-1 items-center gap-2 rounded-xs px-2 py-1 text-left transition-colors duration-140 ease-apple focus-visible:ring-2 focus-visible:ring-accent focus-visible:outline-none disabled:opacity-50",
                              isSelected
                                ? "bg-fill-selected font-medium text-fg"
                                : "text-fg hover:bg-fill-hover",
                            )}
                          >
                            <span className="flex size-3.5 shrink-0 items-center justify-center">
                              {isSelected && <Check size={14} strokeWidth={1.7} aria-hidden />}
                            </span>
                            <span className="truncate font-mono text-meta">{entry.id}</span>
                            {!entry.synced && entry.custom && (
                              <span className="shrink-0 text-meta text-fg-secondary">自定义</span>
                            )}
                          </button>

                          <ModelProbeButton
                            modelId={entry.id}
                            probe={probe}
                            disabled={!configReady || !canTestModel}
                            onTest={() => onTestModel(entry.id)}
                          />
                        </div>

                        {probe?.status === "error" && (
                          <div
                            role="alert"
                            className="px-4 pb-2 pl-9 text-meta text-danger break-words"
                          >
                            {probe.message}
                          </div>
                        )}
                      </li>
                    );
                  })}
                </ul>
              )}
            </>
          )}
        </div>
      )}
    </article>
  );
}
