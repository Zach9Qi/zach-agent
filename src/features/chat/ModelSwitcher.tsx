import { Check, ChevronDown, SlidersHorizontal, X } from "lucide-react";
import { useEffect, useId, useRef, useState } from "react";

import { Button } from "@/lib/ui/button";
import { normalizeIpcError } from "@/services/chat";
import type { IpcError, ProtocolKind, ProviderProfileDto, RuntimeStatusDto } from "@/types/chat";

export interface ModelSwitcherProps {
  isDesktop: boolean;
  runtimeStatus: RuntimeStatusDto | null;
  runtimeLoading?: boolean;
  onSelectModel: (profileId: string, model: string) => Promise<void>;
  onOpenSettings: () => void;
}

const PROTOCOL_SHORT: Record<ProtocolKind, string> = {
  anthropic_messages: "Anthropic",
  openai_chat_completions: "OpenAI Chat",
  openai_responses: "OpenAI Responses",
};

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

// 输入舱左下角模型快速切换浮层（ADR-0013 第 5 节，对齐 patterns.md 第 6 节）。
// 外部点击与捕获阶段 Escape 关闭浮层（避免误触发正在生成的停止快捷键）。
export function ModelSwitcher({
  isDesktop,
  runtimeStatus,
  runtimeLoading = false,
  onSelectModel,
  onOpenSettings,
}: ModelSwitcherProps) {
  const [open, setOpen] = useState(false);
  const [switching, setSwitching] = useState(false);
  const [error, setError] = useState<IpcError | null>(null);
  const containerRef = useRef<HTMLDivElement>(null);
  const dialogId = useId();
  const titleId = useId();

  useEffect(() => {
    if (!open) return;
    const handlePointerDown = (event: PointerEvent) => {
      if (containerRef.current && !containerRef.current.contains(event.target as Node)) {
        setOpen(false);
      }
    };
    const handleKeyDown = (event: globalThis.KeyboardEvent) => {
      if (event.key === "Escape") {
        event.preventDefault();
        event.stopPropagation();
        setOpen(false);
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

  const triggerLabel = !isDesktop
    ? "模型（预览）"
    : runtimeLoading && !runtimeStatus
      ? "读取模型..."
      : activeModel
        ? activeModel
        : activeProfile
          ? `${activeProfile.name}（无模型）`
          : "未配置模型";

  async function handlePick(profileId: string, model: string) {
    if (!isDesktop || switching) return;
    if (profileId === activeProfileId && model === activeModel) {
      setOpen(false);
      return;
    }
    setSwitching(true);
    setError(null);
    try {
      await onSelectModel(profileId, model);
      setOpen(false);
    } catch (err) {
      setError(normalizeIpcError(err));
    } finally {
      setSwitching(false);
    }
  }

  function handleManageClick() {
    setOpen(false);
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
          setOpen((prev) => !prev);
        }}
      >
        <span className="max-w-[200px] truncate">{triggerLabel}</span>
        <ChevronDown size={14} strokeWidth={1.6} aria-hidden />
      </Button>

      {open && (
        <div
          id={dialogId}
          role="dialog"
          aria-labelledby={titleId}
          className="absolute bottom-full left-0 z-20 mb-2 w-[320px] max-w-[calc(100vw-3rem)] rounded-md bg-surface-raised p-2 shadow-popover"
        >
          <div className="flex items-center justify-between gap-2 px-1.5 pb-1.5">
            <h2 id={titleId} className="text-ui font-medium text-fg">
              切换模型
            </h2>
            <Button
              aria-label="关闭模型切换面板"
              className="size-6 rounded-xs"
              onClick={() => setOpen(false)}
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
            <div className="max-h-[260px] space-y-2 overflow-y-auto px-0.5 py-1">
              {profiles.map((profile) => {
                const models = profileAvailableModels(profile);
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
                        {models.map((model) => {
                          const selected =
                            profile.id === activeProfileId && model === activeModel;
                          return (
                            <li key={`${profile.id}:${model}`}>
                              <button
                                type="button"
                                disabled={switching}
                                onClick={() => void handlePick(profile.id, model)}
                                className={`flex w-full items-center justify-between gap-2 rounded-sm px-2 py-1.5 text-left text-ui transition-colors duration-140 ease-apple focus-visible:ring-2 focus-visible:ring-accent focus-visible:outline-none disabled:opacity-50 ${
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
