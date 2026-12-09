import { Check, Minus, Play, Square } from "lucide-react";
import { useEffect, useMemo, useRef, useState } from "react";

import { cn } from "@/lib/cn";
import { Button } from "@/lib/ui/button";
import { ModelName } from "@/lib/ui/model-name";
import { ProviderIcon } from "@/lib/ui/provider-icon";
import { SearchField } from "@/lib/ui/search-field";
import type { ProviderProfileDto } from "@/types/ipc-provider";

import {
  ModelProbeButton,
  ModelProbeErrorRow,
  type ModelProbeState,
} from "./model-probe-state";
import {
  ALL_PROVIDERS_FILTER,
  buildBatchTargets,
  buildTestableModelEntries,
  filterTestableModelEntries,
  findDuplicateModelNames,
  pruneSelectedKeys,
  resolveProviderDisplayLabels,
  resolveSelectionSummary,
  summarizeProbeStates,
  toggleSelectAllFiltered,
  type TestableModelEntry,
} from "./model-test-helpers";
import { combineModels } from "./provider-profile-draft";

export interface ModelTestSectionProps {
  profiles: readonly ProviderProfileDto[];
  configReady: boolean;
  probeStates: Readonly<Record<string, ModelProbeState>>;
  batchRunning: boolean;
  onTestSingle: (profile: ProviderProfileDto, modelId: string) => void;
  onTestBatch: (targets: readonly TestableModelEntry[]) => void;
  onStopBatch: () => void;
  onClearResults: () => void;
}

interface CheckboxIndicatorProps {
  checked: boolean;
  indeterminate?: boolean;
  disabled?: boolean;
  "aria-label": string;
  onChange: () => void;
}

function CheckboxIndicator({
  checked,
  indeterminate = false,
  disabled = false,
  "aria-label": ariaLabel,
  onChange,
}: CheckboxIndicatorProps) {
  const inputRef = useRef<HTMLInputElement>(null);

  useEffect(() => {
    if (inputRef.current) {
      inputRef.current.indeterminate = indeterminate;
    }
  }, [indeterminate]);

  return (
    <span className="relative inline-flex size-4 shrink-0 items-center justify-center">
      <input
        ref={inputRef}
        type="checkbox"
        aria-label={ariaLabel}
        checked={checked}
        disabled={disabled}
        onChange={onChange}
        className="peer absolute inset-0 m-0 size-full opacity-0 disabled:cursor-default"
      />
      <span
        aria-hidden
        className={cn(
          "pointer-events-none flex size-4 items-center justify-center rounded-xs border transition-colors duration-140 ease-apple",
          "peer-focus-visible:ring-2 peer-focus-visible:ring-accent",
          checked || indeterminate
            ? "border-ink bg-ink text-on-ink"
            : "border-border-strong bg-surface-canvas",
          disabled && "opacity-50",
        )}
      >
        {indeterminate ? (
          <Minus size={11} strokeWidth={2.4} />
        ) : checked ? (
          <Check size={11} strokeWidth={2.4} />
        ) : null}
      </span>
    </span>
  );
}

// 独立的「模型测试」区域：支持按服务商筛选、关键词搜索、勾选一个或多个模型批量并发测试与单模型即测；
// 失败原因仅在对应模型行下以 ModelProbeErrorRow 单处展示，避免与右侧操作或页面顶部重复报错。
export function ModelTestSection({
  profiles,
  configReady,
  probeStates,
  batchRunning,
  onTestSingle,
  onTestBatch,
  onStopBatch,
  onClearResults,
}: ModelTestSectionProps) {
  const [providerFilter, setProviderFilter] = useState<string>(ALL_PROVIDERS_FILTER);
  const [query, setQuery] = useState("");
  const [rawSelectedKeys, setRawSelectedKeys] = useState<Set<string>>(() => new Set());

  const effectiveProviderFilter =
    providerFilter !== ALL_PROVIDERS_FILTER && profiles.some((p) => p.id === providerFilter)
      ? providerFilter
      : ALL_PROVIDERS_FILTER;

  const entries = useMemo(() => buildTestableModelEntries(profiles), [profiles]);
  const providerLabels = useMemo(() => resolveProviderDisplayLabels(profiles), [profiles]);
  const duplicateModelNames = useMemo(() => findDuplicateModelNames(entries), [entries]);
  const selectedKeys = useMemo(
    () => pruneSelectedKeys(rawSelectedKeys, entries),
    [rawSelectedKeys, entries],
  );
  const filteredEntries = useMemo(
    () => filterTestableModelEntries(entries, effectiveProviderFilter, query),
    [entries, effectiveProviderFilter, query],
  );
  const selectionSummary = useMemo(
    () => resolveSelectionSummary(filteredEntries, selectedKeys),
    [filteredEntries, selectedKeys],
  );
  const selectedTargets = useMemo(
    () => buildBatchTargets(selectedKeys, entries),
    [selectedKeys, entries],
  );
  const probeSummary = useMemo(
    () => summarizeProbeStates(entries, probeStates),
    [entries, probeStates],
  );

  const trimmedQuery = query.trim();
  const showProviderTabs = profiles.length > 1;
  const showProviderBadge = showProviderTabs && effectiveProviderFilter === ALL_PROVIDERS_FILTER;
  const hasAnyResult = probeSummary.completed > 0 || probeSummary.inFlight > 0;

  const summaryText = (() => {
    if (probeSummary.inFlight > 0) {
      const total = probeSummary.completed + probeSummary.inFlight;
      const parts = [`测试中 ${probeSummary.completed}/${total}`];
      if (probeSummary.ok > 0) parts.push(`${probeSummary.ok} 连通`);
      if (probeSummary.error > 0) parts.push(`${probeSummary.error} 失败`);
      return parts.join(" · ");
    }
    if (probeSummary.completed > 0) {
      const parts: string[] = [];
      if (probeSummary.ok > 0) parts.push(`${probeSummary.ok} 连通`);
      if (probeSummary.error > 0) parts.push(`${probeSummary.error} 失败`);
      return parts.join(" · ");
    }
    return null;
  })();

  function handleToggleOne(key: string) {
    setRawSelectedKeys((prev) => {
      const next = pruneSelectedKeys(prev, entries);
      if (next.has(key)) {
        next.delete(key);
      } else {
        next.add(key);
      }
      return next;
    });
  }

  function handleToggleAllFiltered() {
    setRawSelectedKeys((prev) =>
      toggleSelectAllFiltered(pruneSelectedKeys(prev, entries), filteredEntries),
    );
  }

  return (
    <section aria-label="模型测试" className="space-y-2.5">
      <div className="flex flex-wrap items-center justify-between gap-2 px-1">
        <div className="flex min-w-0 items-center gap-2">
          <h2 className="text-meta font-medium text-fg-secondary">模型测试</h2>
          {summaryText && (
            <span role="status" className="truncate text-meta text-fg-secondary tabular-nums">
              {summaryText}
            </span>
          )}
        </div>
        <div className="flex shrink-0 items-center gap-1.5">
          {probeSummary.failedEntries.length > 0 && !batchRunning && (
            <Button
              variant="plain"
              size="sm"
              disabled={!configReady}
              onClick={() => onTestBatch(probeSummary.failedEntries)}
            >
              重试失败 ({probeSummary.failedEntries.length})
            </Button>
          )}
          {hasAnyResult && !batchRunning && (
            <Button variant="plain" size="sm" onClick={onClearResults}>
              清空结果
            </Button>
          )}
          {batchRunning ? (
            <Button variant="outline" size="sm" onClick={onStopBatch}>
              <Square size={11} strokeWidth={1.8} aria-hidden />
              <span>停止测试</span>
            </Button>
          ) : (
            <Button
              variant="ink"
              size="sm"
              disabled={!configReady || selectedTargets.length === 0}
              onClick={() => onTestBatch(selectedTargets)}
            >
              <Play size={12} strokeWidth={1.8} aria-hidden />
              <span>
                {selectedTargets.length > 0 ? `批量测试 (${selectedTargets.length})` : "批量测试"}
              </span>
            </Button>
          )}
        </div>
      </div>

      <div className="overflow-hidden rounded-md bg-surface-raised shadow-card">
        {entries.length === 0 ? (
          <div className="px-4 py-4 text-center text-meta text-fg-secondary">
            暂无可测试模型，请先为服务商同步或添加模型
          </div>
        ) : (
          <>
            {showProviderTabs && (
              <div
                role="group"
                aria-label="按服务商筛选待测模型"
                className="flex flex-wrap items-center gap-1 border-b border-hairline bg-surface-subtle px-3 py-2"
              >
                <button
                  type="button"
                  aria-pressed={effectiveProviderFilter === ALL_PROVIDERS_FILTER}
                  onClick={() => setProviderFilter(ALL_PROVIDERS_FILTER)}
                  className={cn(
                    "inline-flex h-7 shrink-0 items-center gap-1.5 rounded-sm px-2 text-meta transition-colors duration-140 ease-apple",
                    "focus-visible:ring-2 focus-visible:ring-accent focus-visible:outline-none",
                    effectiveProviderFilter === ALL_PROVIDERS_FILTER
                      ? "bg-control-active font-medium text-fg control-thumb-raised"
                      : "text-fg-secondary hover:bg-fill-hover hover:text-fg",
                  )}
                >
                  <span>全部</span>
                  <span className="text-fg-secondary tabular-nums">{entries.length}</span>
                </button>
                {profiles.map((profile) => {
                  const count = combineModels(profile.syncedModels, profile.customModels).length;
                  const active = effectiveProviderFilter === profile.id;
                  const tabLabel = providerLabels.get(profile.id) ?? profile.name;
                  return (
                    <button
                      key={profile.id}
                      type="button"
                      title={tabLabel}
                      aria-pressed={active}
                      onClick={() => setProviderFilter(profile.id)}
                      className={cn(
                        "inline-flex h-7 max-w-[180px] shrink-0 items-center gap-1.5 rounded-sm px-2 text-meta transition-colors duration-140 ease-apple",
                        "focus-visible:ring-2 focus-visible:ring-accent focus-visible:outline-none",
                        active
                          ? "bg-control-active font-medium text-fg control-thumb-raised"
                          : "text-fg-secondary hover:bg-fill-hover hover:text-fg",
                      )}
                    >
                      <ProviderIcon preset={profile.preset} size={13} className="shrink-0" />
                      <span className="min-w-0 truncate">{tabLabel}</span>
                      <span className="shrink-0 text-fg-secondary tabular-nums">{count}</span>
                    </button>
                  );
                })}
              </div>
            )}

            <div className="flex flex-wrap items-center justify-between gap-x-3 gap-y-2 border-b border-hairline px-3 py-2">
              <div className="flex shrink-0 items-center gap-2">
                <label
                  className={cn(
                    "inline-flex items-center gap-2.5 text-meta text-fg select-none",
                    filteredEntries.length === 0 || batchRunning
                      ? "opacity-50"
                      : "cursor-pointer",
                  )}
                >
                  <CheckboxIndicator
                    checked={selectionSummary.allFilteredSelected}
                    indeterminate={selectionSummary.someFilteredSelected}
                    disabled={filteredEntries.length === 0 || batchRunning}
                    aria-label="全选当前列表模型"
                    onChange={handleToggleAllFiltered}
                  />
                  <span>全选</span>
                </label>
                {selectedTargets.length > 0 && (
                  <>
                    <span className="text-meta text-fg-secondary tabular-nums">
                      已选 {selectedTargets.length} 个
                    </span>
                    {!batchRunning && (
                      <Button
                        variant="plain"
                        size="xs"
                        onClick={() => setRawSelectedKeys(new Set())}
                      >
                        清空选择
                      </Button>
                    )}
                  </>
                )}
              </div>

              <div className="flex min-w-[200px] flex-1 items-center justify-end gap-2">
                <div className="w-full max-w-[260px]">
                  <SearchField
                    value={query}
                    onValueChange={setQuery}
                    aria-label="搜索待测模型"
                    clearLabel="清空测试模型搜索"
                    placeholder={showProviderTabs ? "搜索模型或服务商…" : "搜索模型…"}
                    size="sm"
                    surface="subtle"
                    preventEnterSubmit
                  />
                </div>
                <span className="shrink-0 text-meta text-fg-secondary tabular-nums">
                  {trimmedQuery || effectiveProviderFilter !== ALL_PROVIDERS_FILTER
                    ? `${filteredEntries.length} / ${entries.length}`
                    : `${entries.length} 个模型`}
                </span>
              </div>
            </div>

            {filteredEntries.length === 0 ? (
              <div className="flex flex-wrap items-center justify-center gap-x-2 gap-y-1 bg-surface-canvas px-4 py-5 text-center text-meta text-fg-secondary">
                <span className="min-w-0 break-all">
                  {trimmedQuery ? `未找到匹配“${trimmedQuery}”的模型` : "当前服务商暂无可用模型"}
                </span>
                {trimmedQuery && (
                  <Button
                    variant="plain"
                    size="xs"
                    className="shrink-0"
                    onClick={() => setQuery("")}
                  >
                    清空筛选
                  </Button>
                )}
              </div>
            ) : (
              <ul
                aria-label="待测模型列表"
                className="max-h-[300px] divide-y divide-hairline overflow-y-auto bg-surface-canvas"
              >
                {filteredEntries.map((entry) => {
                  const isSelected = selectedKeys.has(entry.key);
                  const probe = probeStates[entry.key];
                  const rowDisabled = !configReady || batchRunning;
                  const providerLabel = providerLabels.get(entry.profile.id) ?? entry.profile.name;
                  const isDuplicateModel = duplicateModelNames.has(entry.model);
                  return (
                    <li key={entry.key} className={isSelected ? "bg-fill-selected" : undefined}>
                      <div
                        className={cn(
                          "flex items-center justify-between gap-2 pr-2 transition-colors duration-140 ease-apple",
                          !isSelected && !rowDisabled && "hover:bg-fill-hover",
                        )}
                      >
                        <label
                          className={cn(
                            "flex min-w-0 flex-1 items-center gap-2.5 py-2 pr-2 pl-3 select-none",
                            rowDisabled ? "opacity-80" : "cursor-pointer",
                          )}
                        >
                          <CheckboxIndicator
                            checked={isSelected}
                            disabled={rowDisabled}
                            aria-label={
                              showProviderTabs
                                ? `选择 ${providerLabel} 的 ${entry.model}`
                                : `选择模型 ${entry.model}`
                            }
                            onChange={() => handleToggleOne(entry.key)}
                          />
                          <span className="flex min-w-0 flex-1 items-center gap-2">
                            <span className="flex min-w-0 flex-1 items-center gap-1.5">
                              <ModelName model={entry.model} selected={isSelected} />
                              {!entry.synced && entry.custom && (
                                <span className="shrink-0 text-meta text-fg-secondary">自定义</span>
                              )}
                            </span>
                            {showProviderBadge && (
                              <span
                                data-provider-tag={entry.profile.id}
                                data-duplicate-model={isDuplicateModel ? "true" : undefined}
                                title={
                                  entry.profile.apiKeyConfigured
                                    ? providerLabel
                                    : `${providerLabel}（未配密钥）`
                                }
                                className={cn(
                                  "inline-flex max-w-[180px] shrink-0 items-center gap-1 rounded-xs border px-1.5 py-0.5 text-meta leading-none",
                                  isSelected ? "bg-surface-raised" : "bg-surface-subtle",
                                  isDuplicateModel
                                    ? "border-border-strong font-medium text-fg"
                                    : "border-hairline text-fg-secondary",
                                )}
                              >
                                <ProviderIcon
                                  preset={entry.profile.preset}
                                  size={12}
                                  className="shrink-0"
                                />
                                <span className="truncate">{providerLabel}</span>
                              </span>
                            )}
                          </span>
                        </label>

                        <div
                          className={cn(
                            "flex shrink-0 items-center justify-end",
                            showProviderBadge && "min-w-[116px]",
                          )}
                        >
                          <ModelProbeButton
                            modelId={entry.model}
                            {...(showProviderBadge ? { contextLabel: providerLabel } : {})}
                            probe={probe}
                            disabled={!configReady || batchRunning}
                            onTest={() => onTestSingle(entry.profile, entry.model)}
                          />
                        </div>
                      </div>

                      {probe?.status === "error" && (
                        <ModelProbeErrorRow message={probe.message} indentClass="pl-9.5" />
                      )}
                    </li>
                  );
                })}
              </ul>
            )}
          </>
        )}
      </div>
    </section>
  );
}
