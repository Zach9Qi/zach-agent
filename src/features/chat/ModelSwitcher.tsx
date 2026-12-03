import { Check, ChevronDown, SlidersHorizontal, X } from "lucide-react";
import { useEffect, useId, useRef, useState } from "react";

import { Button } from "@/lib/ui/button";
import { normalizeIpcError } from "@/services/chat";
import type {
  IpcError,
  ProtocolKind,
  ProviderProfileDto,
  ReasoningEffort,
  RuntimeStatusDto,
} from "@/types/chat";

export interface ModelSwitcherProps {
  isDesktop: boolean;
  runtimeStatus: RuntimeStatusDto | null;
  runtimeLoading?: boolean;
  onSelectModel: (profileId: string, model: string) => Promise<void>;
  onSetModelReasoningEffort?: (
    profileId: string,
    model: string,
    effort: ReasoningEffort | null,
  ) => Promise<void>;
  onOpenSettings: () => void;
}

const PROTOCOL_SHORT: Record<ProtocolKind, string> = {
  anthropic_messages: "Anthropic",
  openai_chat_completions: "OpenAI Chat",
  openai_responses: "OpenAI Responses",
};

const REASONING_EFFORT_LABELS: Record<ReasoningEffort, string> = {
  none: "关闭",
  minimal: "最低",
  low: "低",
  medium: "中",
  high: "高",
  xhigh: "极高",
  max: "最高",
};

function formatEffortLabel(effort: ReasoningEffort | null | undefined): string {
  return effort ? REASONING_EFFORT_LABELS[effort] : "默认";
}

function profileAvailableModels(profile: ProviderProfileDto): string[] {
  const seen = new Set<string>();
  const out: string[] = [];
  for (const model of [...profile.syncedModels, ...profile.customModels]) {
    if (!seen.has(model)) {
      seen.add(model);
      out.push(model);
    }
  }
  return out;
}

// 输入舱左下角模型快速切换与按模型推理强度浮层（ADR-0013 第 5 节、ADR-0014 决策 10）。
// 外部点击与捕获阶段 Escape 关闭浮层（避免误触发正在生成的停止快捷键）；
// 推理强度单选组内联渲染在浮层 DOM 内，不借用 portal Select，防止外部点击判定误关浮层。
export function ModelSwitcher({
  isDesktop,
  runtimeStatus,
  runtimeLoading = false,
  onSelectModel,
  onSetModelReasoningEffort,
  onOpenSettings,
}: ModelSwitcherProps) {
  const [open, setOpen] = useState(false);
  const [switching, setSwitching] = useState(false);
  const [expandedRowKey, setExpandedRowKey] = useState<string | null>(null);
  const [pendingEffort, setPendingEffort] = useState<{
    rowKey: string;
    effort: ReasoningEffort | null;
  } | null>(null);
  const [error, setError] = useState<IpcError | null>(null);
  const containerRef = useRef<HTMLDivElement>(null);
  const dialogId = useId();
  const titleId = useId();

  function closePopover() {
    setOpen(false);
    setExpandedRowKey(null);
  }

  useEffect(() => {
    if (!open) return;
    const handlePointerDown = (event: PointerEvent) => {
      if (containerRef.current && !containerRef.current.contains(event.target as Node)) {
        closePopover();
      }
    };
    const handleKeyDown = (event: globalThis.KeyboardEvent) => {
      if (event.key === "Escape") {
        event.preventDefault();
        event.stopPropagation();
        closePopover();
      }
    };
    window.addEventListener("pointerdown", handlePointerDown);
    window.addEventListener("keydown", handleKeyDown, true);
    return () => {
      window.removeEventListener("pointerdown", handlePointerDown);
      window.removeEventListener("keydown", handleKeyDown, true);
    };
  }, [open]);

  const profiles = runtimeStatus?.profiles ?? [];
  const activeProfileId = runtimeStatus?.activeProfileId ?? null;
  const activeModel = runtimeStatus?.activeModel ?? null;
  const activeProfile = activeProfileId
    ? (profiles.find((p) => p.id === activeProfileId) ?? null)
    : null;
  const activeRowKey = activeProfile && activeModel ? `${activeProfile.id}:${activeModel}` : null;
  const activeEffort: ReasoningEffort | null =
    activeRowKey && pendingEffort?.rowKey === activeRowKey
      ? pendingEffort.effort
      : activeProfile && activeModel
        ? (activeProfile.reasoningEfforts[activeModel] ?? null)
        : null;

  const triggerLabel = !isDesktop
    ? "模型（预览）"
    : runtimeLoading && !runtimeStatus
      ? "读取模型..."
      : activeModel
        ? activeEffort
          ? `${activeModel} · ${REASONING_EFFORT_LABELS[activeEffort]}`
          : activeModel
        : activeProfile
          ? `${activeProfile.name}（无模型）`
          : "未配置模型";

  const busy = switching || pendingEffort !== null;

  async function handlePick(profileId: string, model: string) {
    if (!isDesktop || busy) return;
    if (profileId === activeProfileId && model === activeModel) {
      closePopover();
      return;
    }
    setSwitching(true);
    setError(null);
    try {
      await onSelectModel(profileId, model);
      closePopover();
    } catch (err) {
      setError(normalizeIpcError(err));
    } finally {
      setSwitching(false);
    }
  }

  async function handleSelectEffort(
    profile: ProviderProfileDto,
    model: string,
    effort: ReasoningEffort | null,
  ) {
    if (!isDesktop || busy || !onSetModelReasoningEffort) return;
    const current = profile.reasoningEfforts[model] ?? null;
    if (current === effort) return;
    const rowKey = `${profile.id}:${model}`;
    setPendingEffort({ rowKey, effort });
    setError(null);
    try {
      await onSetModelReasoningEffort(profile.id, model, effort);
    } catch (err) {
      setError(normalizeIpcError(err));
    } finally {
      setPendingEffort(null);
    }
  }

  function handleManageClick() {
    closePopover();
    onOpenSettings();
  }

  return (
    <div ref={containerRef} className="relative">
      <Button
        aria-label={`模型配置：${triggerLabel}`}
        aria-expanded={open}
        aria-controls={open ? dialogId : undefined}
        aria-haspopup="dialog"
        className="-ml-1.5 h-7 gap-1 px-2"
        onClick={() => {
          setError(null);
          if (open) {
            closePopover();
          } else {
            setOpen(true);
          }
        }}
      >
        <span className="max-w-[240px] truncate">{triggerLabel}</span>
        <ChevronDown size={14} strokeWidth={1.6} aria-hidden />
      </Button>

      {open && (
        <div
          id={dialogId}
          role="dialog"
          aria-labelledby={titleId}
          className="absolute bottom-full left-0 z-20 mb-2 w-[344px] max-w-[calc(100vw-3rem)] rounded-md bg-surface-raised p-2 shadow-popover"
        >
          <div className="flex items-center justify-between gap-2 px-1.5 pb-1.5">
            <h2 id={titleId} className="text-ui font-medium text-fg">
              切换模型
            </h2>
            <Button
              aria-label="关闭模型切换面板"
              className="size-6 rounded-xs"
              onClick={closePopover}
            >
              <X size={14} strokeWidth={1.6} aria-hidden />
            </Button>
          </div>

          {!isDesktop ? (
            <p
              role="status"
              className="rounded-sm bg-surface-subtle px-2.5 py-2 text-meta text-fg-secondary"
            >
              当前为浏览器预览模式，切换模型与同步配置仅在桌面应用中可用。
            </p>
          ) : profiles.length === 0 ? (
            <p className="px-2 py-3 text-meta text-fg-secondary">
              尚未添加任何模型连接配置，请前往设置新增连接。
            </p>
          ) : (
            <div className="max-h-[300px] space-y-2 overflow-y-auto px-0.5 py-1">
              {profiles.map((profile) => {
                const models = profileAvailableModels(profile);
                const effortOptions: Array<{
                  key: string;
                  value: ReasoningEffort | null;
                  label: string;
                }> = [
                  { key: "default", value: null, label: "默认" },
                  ...profile.supportedReasoningEfforts.map((effort) => ({
                    key: effort,
                    value: effort,
                    label: REASONING_EFFORT_LABELS[effort],
                  })),
                ];

                return (
                  <div key={profile.id} className="space-y-0.5">
                    <div className="flex items-center justify-between gap-2 px-2 py-1 text-meta text-fg-secondary">
                      <span className="truncate font-medium">
                        {profile.name} · {PROTOCOL_SHORT[profile.protocol]}
                      </span>
                      {!profile.apiKeyConfigured && (
                        <span className="shrink-0 text-meta text-warning">未配密钥</span>
                      )}
                    </div>
                    {models.length === 0 ? (
                      <p className="px-2 py-1 text-meta text-fg-secondary">暂无可用模型</p>
                    ) : (
                      <ul className="space-y-0.5">
                        {models.map((model, modelIndex) => {
                          const rowKey = `${profile.id}:${model}`;
                          const selected =
                            profile.id === activeProfileId && model === activeModel;
                          const isExpanded = expandedRowKey === rowKey;
                          const displayedEffort =
                            pendingEffort?.rowKey === rowKey
                              ? pendingEffort.effort
                              : (profile.reasoningEfforts[model] ?? null);
                          const effortLabel = formatEffortLabel(displayedEffort);
                          const groupId = `${dialogId}-effort-${profile.id}-${modelIndex}`;

                          return (
                            <li key={rowKey} className="space-y-1">
                              <div className="flex items-center gap-1">
                                <button
                                  type="button"
                                  disabled={busy}
                                  onClick={() => void handlePick(profile.id, model)}
                                  className={`flex min-w-0 flex-1 items-center justify-between gap-2 rounded-sm px-2 py-1.5 text-left text-ui transition-colors duration-140 ease-apple focus-visible:ring-2 focus-visible:ring-accent focus-visible:outline-none disabled:opacity-50 ${
                                    selected
                                      ? "bg-fill-selected font-medium text-fg"
                                      : "text-fg hover:bg-fill-hover"
                                  }`}
                                >
                                  <span className="truncate font-mono text-meta">{model}</span>
                                  {selected && (
                                    <Check
                                      size={14}
                                      strokeWidth={1.6}
                                      aria-hidden
                                      className="shrink-0 text-fg"
                                    />
                                  )}
                                </button>
                                <button
                                  type="button"
                                  aria-label={`设置 ${model} 推理强度：${effortLabel}`}
                                  aria-expanded={isExpanded}
                                  aria-controls={isExpanded ? groupId : undefined}
                                  disabled={busy || !onSetModelReasoningEffort}
                                  onClick={() => {
                                    setError(null);
                                    setExpandedRowKey((prev) => (prev === rowKey ? null : rowKey));
                                  }}
                                  className={`inline-flex h-7 shrink-0 items-center gap-1 rounded-sm px-2 text-meta transition-colors duration-140 ease-apple focus-visible:ring-2 focus-visible:ring-accent focus-visible:outline-none disabled:opacity-50 ${
                                    isExpanded
                                      ? "bg-fill-selected text-fg"
                                      : displayedEffort !== null
                                        ? "text-fg hover:bg-fill-hover"
                                        : "text-fg-secondary hover:bg-fill-hover hover:text-fg"
                                  }`}
                                >
                                  <span>{effortLabel}</span>
                                  <ChevronDown
                                    size={12}
                                    strokeWidth={1.6}
                                    aria-hidden
                                    className={`transition-transform duration-140 ease-apple ${
                                      isExpanded ? "rotate-180" : ""
                                    }`}
                                  />
                                </button>
                              </div>

                              {isExpanded && (
                                <div
                                  id={groupId}
                                  role="radiogroup"
                                  aria-label={`${model} 推理强度`}
                                  className="flex flex-wrap items-center gap-1 rounded-sm bg-surface-subtle px-1.5 py-1"
                                >
                                  {effortOptions.map((option) => {
                                    const checked = displayedEffort === option.value;
                                    return (
                                      <button
                                        key={option.key}
                                        type="button"
                                        role="radio"
                                        aria-checked={checked}
                                        disabled={busy}
                                        onClick={() =>
                                          void handleSelectEffort(profile, model, option.value)
                                        }
                                        className={`h-6 rounded-xs px-2 text-meta transition-colors duration-140 ease-apple focus-visible:ring-2 focus-visible:ring-accent focus-visible:outline-none disabled:opacity-50 ${
                                          checked
                                            ? "bg-ink font-medium text-on-ink"
                                            : "text-fg-secondary hover:bg-fill-hover hover:text-fg"
                                        }`}
                                      >
                                        {option.label}
                                      </button>
                                    );
                                  })}
                                </div>
                              )}
                            </li>
                          );
                        })}
                      </ul>
                    )}
                  </div>
                );
              })}
            </div>
          )}

          {error && (
            <div
              role="alert"
              className="mt-1.5 rounded-sm bg-danger-soft px-2.5 py-1.5 text-meta text-danger"
            >
              {error.message}
            </div>
          )}

          <div className="mt-1.5 border-t border-hairline pt-1.5">
            <Button
              variant="plain"
              className="h-8 w-full justify-start gap-2 px-2 text-fg-secondary"
              onClick={handleManageClick}
            >
              <SlidersHorizontal size={14} strokeWidth={1.6} aria-hidden />
              <span>管理连接与模型...</span>
            </Button>
          </div>
        </div>
      )}
    </div>
  );
}
