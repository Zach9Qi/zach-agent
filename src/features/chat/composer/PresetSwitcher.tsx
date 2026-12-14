import Check from "~icons/lucide/check";
import ChevronDown from "~icons/lucide/chevron-down";
import FileText from "~icons/lucide/file-text";
import Settings from "~icons/lucide/settings";
import SlidersHorizontal from "~icons/lucide/sliders-horizontal";
import Terminal from "~icons/lucide/terminal";
import X from "~icons/lucide/x";
import {
  useEffect,
  useId,
  useLayoutEffect,
  useMemo,
  useRef,
  useState,
  type KeyboardEvent,
} from "react";

import { cn } from "@/lib/cn";
import { Button } from "@/lib/ui/button";
import { findEdgeEnabledIndex, findNextEnabledIndex } from "@/lib/ui/option-navigation";
import { useDismissibleLayer } from "@/lib/ui/use-dismissible-layer";
import type { IpcError } from "@/types/ipc-common";
import type { PresetSummaryDto } from "@/types/ipc-prompts";

import {
  computeAvailablePopoverHeightAbove,
  computePopoverHorizontalBounds,
  observePopoverBounds,
} from "./popover-bounds";

export interface PresetSwitcherProps {
  isDesktop: boolean;
  active?: boolean;
  presetId: string | null;
  presets: readonly PresetSummaryDto[];
  loading?: boolean;
  presetsError?: IpcError | null;
  disabled?: boolean;
  saving?: boolean;
  error?: IpcError | null;
  onSelectPreset: (presetId: string | null) => Promise<boolean>;
  onClearError?: () => void;
  onRetryLoad?: () => void;
  onOpenChange?: (open: boolean) => void;
  onOpenPromptSettings?: () => void;
}

const MAX_POPOVER_HEIGHT = 340;
const MIN_POPOVER_HEIGHT = 160;
const POPOVER_PREFERRED_WIDTH = 312;

interface PresetOptionItem {
  readonly id: string | null;
  readonly label: string;
  readonly description: string;
  readonly scopeLabel?: string;
  readonly isBuiltinCode: boolean;
  readonly disabled?: boolean;
}

interface PresetSwitcherContentProps extends PresetSwitcherProps {
  suppressed: boolean;
}

function PresetSwitcherContent({
  isDesktop,
  suppressed,
  presetId,
  presets,
  loading = false,
  presetsError = null,
  disabled = false,
  saving = false,
  error = null,
  onSelectPreset,
  onClearError,
  onRetryLoad,
  onOpenChange,
  onOpenPromptSettings,
}: PresetSwitcherContentProps) {
  const [open, setOpen] = useState(false);
  const containerRef = useRef<HTMLDivElement>(null);
  const triggerRef = useRef<HTMLButtonElement>(null);
  const dialogRef = useRef<HTMLDivElement>(null);
  const optionRefs = useRef<Array<HTMLButtonElement | null>>([]);
  const dialogId = useId();
  const titleId = useId();

  const effectiveOpen = open && !suppressed;

  useEffect(() => {
    onOpenChange?.(effectiveOpen);
    return () => {
      onOpenChange?.(false);
    };
  }, [effectiveOpen, onOpenChange]);

  useLayoutEffect(() => {
    const dialog = dialogRef.current;
    if (!effectiveOpen || !dialog) return;
    const update = () => {
      const maxHeight = computeAvailablePopoverHeightAbove(
        triggerRef.current,
        MIN_POPOVER_HEIGHT,
        MAX_POPOVER_HEIGHT,
      );
      dialog.style.maxHeight = maxHeight !== null ? `${maxHeight}px` : "";
      const horiz = computePopoverHorizontalBounds(
        containerRef.current,
        POPOVER_PREFERRED_WIDTH,
      );
      dialog.style.width = horiz !== null ? `${horiz.width}px` : "";
      dialog.style.left = horiz !== null ? `${horiz.left}px` : "";
    };
    const cleanup = observePopoverBounds(containerRef.current, update);
    return () => {
      cleanup();
      dialog.style.maxHeight = "";
      dialog.style.width = "";
      dialog.style.left = "";
    };
  }, [effectiveOpen]);

  function closeAndFocusTrigger() {
    setOpen(false);
    triggerRef.current?.focus();
  }

  useDismissibleLayer({
    open: effectiveOpen,
    refs: [containerRef],
    onDismiss: (reason) => {
      if (reason === "escape") {
        closeAndFocusTrigger();
      } else {
        setOpen(false);
      }
    },
  });

  const options = useMemo<PresetOptionItem[]>(() => {
    const items: PresetOptionItem[] = [
      {
        id: null,
        label: "通用",
        description: "仅加载基础内核与全局规则，不绑定预设",
        isBuiltinCode: false,
      },
    ];
    for (const preset of presets) {
      items.push({
        id: preset.id,
        label: preset.name,
        description: preset.description,
        scopeLabel: preset.scope === "builtin" ? "内置" : "自定义",
        isBuiltinCode: preset.id === "code-assistant",
      });
    }
    return items;
  }, [presets]);

  const activePreset = presetId !== null ? presets.find((item) => item.id === presetId) : undefined;
  const triggerLabel = !isDesktop
    ? "通用"
    : presetId === null
      ? "通用"
      : (activePreset?.name ?? presetId);

  function handleToggle() {
    if (suppressed) return;
    setOpen((prev) => {
      const next = !prev;
      if (next) {
        onClearError?.();
      }
      return next;
    });
  }

  async function handlePick(nextPresetId: string | null) {
    if (!isDesktop || disabled || saving) return;
    if (nextPresetId === presetId) {
      onClearError?.();
      setOpen(false);
      return;
    }
    const ok = await onSelectPreset(nextPresetId);
    if (ok) {
      setOpen(false);
    }
  }

  function handleOptionKeyDown(index: number, event: KeyboardEvent<HTMLButtonElement>) {
    let targetIndex = -1;
    if (event.key === "ArrowDown" || event.key === "ArrowRight") {
      targetIndex = findNextEnabledIndex(options, index, 1);
    } else if (event.key === "ArrowUp" || event.key === "ArrowLeft") {
      targetIndex = findNextEnabledIndex(options, index, -1);
    } else if (event.key === "Home") {
      targetIndex = findEdgeEnabledIndex(options, true);
    } else if (event.key === "End") {
      targetIndex = findEdgeEnabledIndex(options, false);
    }
    if (targetIndex < 0) return;
    event.preventDefault();
    optionRefs.current[targetIndex]?.focus();
  }

  return (
    <div ref={containerRef} className="relative min-w-0 max-w-[180px]">
      <Button
        ref={triggerRef}
        size="sm"
        aria-label={`角色预设：${triggerLabel}`}
        aria-expanded={effectiveOpen}
        aria-controls={effectiveOpen ? dialogId : undefined}
        aria-haspopup="dialog"
        title={
          activePreset
            ? `${activePreset.name} — ${activePreset.description}`
            : presetId !== null
              ? `当前预设：${presetId}（未在已启用列表中找到）`
              : "通用模式（未绑定角色预设）"
        }
        disabled={disabled || saving}
        className={cn(
          "max-w-full min-w-0 gap-1.5 border border-hairline bg-surface-subtle px-2 hover:border-border-strong hover:bg-fill-hover",
          presetId !== null ? "text-fg" : "text-fg-secondary",
        )}
        onClick={handleToggle}
      >
        {activePreset?.id === "code-assistant" ? (
          <Terminal size={14} strokeWidth={1.7} aria-hidden className="shrink-0 text-accent" />
        ) : (
          <SlidersHorizontal
            size={14}
            strokeWidth={1.6}
            aria-hidden
            className={cn("shrink-0", presetId !== null ? "text-accent" : "text-fg-secondary")}
          />
        )}
        <span className="min-w-0 truncate">{triggerLabel}</span>
        <ChevronDown size={14} strokeWidth={1.6} aria-hidden className="shrink-0 text-fg-secondary" />
      </Button>

      {effectiveOpen && (
        <div
          ref={dialogRef}
          id={dialogId}
          role="dialog"
          aria-labelledby={titleId}
          className="absolute bottom-full left-0 z-20 mb-2 flex w-[312px] max-w-[calc(100vw-3rem)] flex-col overflow-hidden rounded-md bg-surface-raised p-2 shadow-popover"
        >
          <div className="flex shrink-0 items-center justify-between gap-2 px-1.5 pb-1.5">
            <h2 id={titleId} className="text-ui font-medium text-fg">
              角色预设
            </h2>
            <div className="flex items-center gap-0.5">
              {onOpenPromptSettings && (
                <Button
                  size="icon-sm"
                  aria-label="管理指令与预设"
                  title="管理指令与预设"
                  onClick={() => {
                    setOpen(false);
                    onOpenPromptSettings();
                  }}
                >
                  <Settings size={14} strokeWidth={1.6} aria-hidden />
                </Button>
              )}
              <Button
                aria-label="关闭角色预设面板"
                title="关闭"
                size="icon-sm"
                onClick={closeAndFocusTrigger}
              >
                <X size={14} strokeWidth={1.6} aria-hidden />
              </Button>
            </div>
          </div>

          {!isDesktop ? (
            <p
              role="status"
              className="rounded-sm bg-surface-subtle px-2.5 py-2 text-meta text-fg-secondary"
            >
              当前为浏览器预览模式，切换角色预设仅在桌面应用中可用。
            </p>
          ) : (
            <>
              <div
                role="radiogroup"
                aria-label="角色预设选项"
                className="min-h-0 flex-1 space-y-0.5 overflow-y-auto px-0.5 py-0.5"
              >
                {options.map((option, index) => {
                  const selected = option.id === presetId;
                  return (
                    <button
                      key={option.id ?? "__general__"}
                      ref={(el) => {
                        optionRefs.current[index] = el;
                      }}
                      type="button"
                      role="radio"
                      aria-checked={selected}
                      disabled={saving}
                      onClick={() => void handlePick(option.id)}
                      onKeyDown={(event) => handleOptionKeyDown(index, event)}
                      className={cn(
                        "flex w-full items-start justify-between gap-2 rounded-sm px-2 py-1.5 text-left transition-colors duration-140 ease-apple focus-visible:ring-2 focus-visible:ring-accent focus-visible:outline-none disabled:opacity-50",
                        selected
                          ? "bg-fill-selected text-fg"
                          : "text-fg hover:bg-fill-hover",
                      )}
                    >
                      {option.id === null ? (
                        <SlidersHorizontal
                          size={14}
                          strokeWidth={1.6}
                          aria-hidden
                          className="mt-0.5 shrink-0 text-fg-secondary"
                        />
                      ) : option.isBuiltinCode ? (
                        <Terminal
                          size={14}
                          strokeWidth={1.6}
                          aria-hidden
                          className={cn("mt-0.5 shrink-0", selected ? "text-accent" : "text-fg-secondary")}
                        />
                      ) : (
                        <FileText
                          size={14}
                          strokeWidth={1.6}
                          aria-hidden
                          className={cn("mt-0.5 shrink-0", selected ? "text-accent" : "text-fg-secondary")}
                        />
                      )}
                      <div className="min-w-0 flex-1">
                        <div className="flex items-center justify-between gap-2">
                          <span className={cn("truncate text-ui", selected && "font-medium")}>
                            {option.label}
                          </span>
                          {option.scopeLabel && (
                            <span className="shrink-0 text-meta text-fg-secondary">
                              {option.scopeLabel}
                            </span>
                          )}
                        </div>
                        {option.description.trim() !== "" && (
                          <div className="text-meta text-fg-secondary break-words">
                            {option.description}
                          </div>
                        )}
                      </div>
                      {selected && (
                        <Check
                          size={14}
                          strokeWidth={1.6}
                          aria-hidden
                          className="mt-0.5 shrink-0 text-fg"
                        />
                      )}
                    </button>
                  );
                })}
              </div>

              {loading && presets.length === 0 && (
                <p role="status" className="mt-1 px-2 py-1 text-meta text-fg-secondary">
                  正在读取角色预设…
                </p>
              )}

              {presetsError && (
                <div
                  role="alert"
                  className="mt-1.5 flex items-center justify-between gap-2 rounded-sm bg-danger-soft px-2.5 py-1.5 text-meta text-danger"
                >
                  <span className="min-w-0 flex-1 break-words">{presetsError.message}</span>
                  {onRetryLoad && (
                    <Button variant="plain" size="xs" onClick={onRetryLoad}>
                      重试
                    </Button>
                  )}
                </div>
              )}

              {error && (
                <div
                  role="alert"
                  className="mt-1.5 rounded-sm bg-danger-soft px-2.5 py-1.5 break-words text-meta text-danger"
                >
                  {error.message}
                </div>
              )}
            </>
          )}
        </div>
      )}
    </div>
  );
}

/** 输入舱底部的轻量角色预设切换胶囊与 shadow-popover 浮层（ADR-0032 第 5 节）。 */
export function PresetSwitcher(props: PresetSwitcherProps) {
  const suppressed = Boolean(props.disabled) || !(props.active ?? true);
  return (
    <PresetSwitcherContent
      key={suppressed ? "suppressed" : "active"}
      {...props}
      suppressed={suppressed}
    />
  );
}
