import { Check, ChevronDown, Pencil, RefreshCw, Trash2 } from "lucide-react";
import { useId, useState } from "react";

import { cn } from "@/lib/cn";
import { Button } from "@/lib/ui/button";
import { ModelName } from "@/lib/ui/model-name";
import { ProviderIconTile } from "@/lib/ui/provider-icon";
import { SearchField } from "@/lib/ui/search-field";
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
      className="overflow-hidden rounded-md border border-hairline bg-surface-subtle"
    >
      <div
        className={cn(
          "relative isolate flex items-center gap-2 py-3 pr-2.5 pl-3.5 transition-colors duration-140 ease-apple hover:bg-fill-hover",
          expanded ? "rounded-t-md" : "rounded-md",
        )}
      >
        <button
          type="button"
          aria-expanded={expanded}
          aria-controls={panelId}
          onClick={onToggleExpand}
          className={cn(
            "flex min-w-0 flex-1 items-center gap-3 text-left focus-visible:outline-none",
            "after:absolute after:inset-0",
            expanded ? "after:rounded-t-md" : "after:rounded-md",
            "focus-visible:after:ring-2 focus-visible:after:ring-inset focus-visible:after:ring-accent",
          )}
        >
          <ProviderIconTile preset={profile.preset} />
          <div className="min-w-0 flex-1">
            <div className="flex flex-wrap items-center gap-1.5">
              <span className="truncate text-ui font-semibold text-fg">{profile.name}</span>
              {isCurrent && (
                <span className="rounded-xs bg-fill-selected px-1.5 py-0.5 text-meta leading-none font-medium text-fg">
                  使用中
                </span>
              )}
              {!profile.apiKeyConfigured && (
                <span className="text-meta text-warning">未配密钥</span>
              )}
            </div>
            <p className="mt-0.5 truncate text-meta text-fg-secondary tabular-nums">
              {metaParts.join(" · ")}
            </p>
          </div>
        </button>

        <div className="relative z-10 flex shrink-0 items-center gap-0.5">
          {profile.supportsModelListing && (
            <Button
              variant="plain"
              size="icon-md"
              aria-label={`刷新 ${profile.name} 模型列表`}
              title={refreshing ? "正在刷新模型…" : "刷新模型列表"}
              className="text-fg-secondary hover:text-fg"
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
            size="icon-md"
            aria-label={`编辑 ${profile.name}`}
            title="编辑配置"
            className="text-fg-secondary hover:text-fg"
            disabled={!configReady || listBusy}
            onClick={onEdit}
          >
            <Pencil size={14} strokeWidth={1.6} aria-hidden />
          </Button>
          <Button
            variant="plain"
            size="icon-md"
            aria-label={`删除 ${profile.name}`}
            title="删除服务商"
            className="text-fg-secondary hover:text-danger"
            disabled={!configReady || listBusy}
            onClick={onDelete}
          >
            <Trash2 size={14} strokeWidth={1.6} aria-hidden />
          </Button>
          <Button
            variant="plain"
            size="icon-md"
            aria-label={expanded ? `收起 ${profile.name} 模型列表` : `展开 ${profile.name} 模型列表`}
            aria-expanded={expanded}
            aria-controls={panelId}
            className="text-fg-secondary hover:text-fg"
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
                  size="sm"
                  disabled={!configReady || listBusy || refreshing}
                  onClick={onRefresh}
                >
                  <RefreshCw size={12} strokeWidth={1.6} aria-hidden />
                  <span>{refreshing ? "同步中…" : "同步模型"}</span>
                </Button>
              ) : (
                <Button
                  variant="outline"
                  size="sm"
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
                <SearchField
                  value={modelQuery}
                  onValueChange={setModelQuery}
                  aria-label={`搜索 ${profile.name} 模型`}
                  clearLabel={`清空 ${profile.name} 模型搜索`}
                  placeholder="搜索模型…"
                  size="sm"
                  surface="subtle"
                />
                <span className="shrink-0 text-meta text-fg-secondary tabular-nums">
                  {trimmedQuery
                    ? `${filteredModels.length} / ${models.length}`
                    : `${models.length} 个模型`}
                </span>
              </div>

              {filteredModels.length === 0 ? (
                <div className="flex flex-wrap items-center justify-center gap-x-2 gap-y-1 px-4 py-4 text-center text-meta text-fg-secondary">
                  <span className="min-w-0 break-all">未找到匹配“{trimmedQuery}”的模型</span>
                  <Button
                    variant="plain"
                    size="xs"
                    className="shrink-0"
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
                    const rowDisabled = !configReady || listBusy;
                    return (
                      <li key={entry.id} className={isSelected ? "bg-fill-selected" : undefined}>
                        <div
                          className={cn(
                            "relative isolate flex items-center justify-between gap-2 pr-2 transition-colors duration-140 ease-apple",
                            !isSelected && !rowDisabled && "hover:bg-fill-hover",
                          )}
                        >
                          <button
                            type="button"
                            disabled={rowDisabled}
                            onClick={() => onSelectModel(entry.id)}
                            className={cn(
                              "flex min-w-0 flex-1 items-center gap-2 py-2 pr-2 pl-3.5 text-left transition-colors duration-140 ease-apple focus-visible:outline-none disabled:opacity-50",
                              "after:absolute after:inset-0",
                              "focus-visible:after:ring-2 focus-visible:after:ring-inset focus-visible:after:ring-accent",
                              isSelected ? "font-medium text-fg" : "text-fg",
                            )}
                          >
                            <span className="flex size-3.5 shrink-0 items-center justify-center">
                              {isSelected && <Check size={14} strokeWidth={1.8} aria-hidden />}
                            </span>
                            <ModelName model={entry.id} selected={isSelected} />
                            {!entry.synced && entry.custom && (
                              <span className="shrink-0 text-meta text-fg-secondary">自定义</span>
                            )}
                          </button>

                          <div className="relative z-10 flex shrink-0 items-center">
                            <ModelProbeButton
                              modelId={entry.id}
                              probe={probe}
                              disabled={!configReady || !canTestModel}
                              onTest={() => onTestModel(entry.id)}
                            />
                          </div>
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
