import { useEffect, useLayoutEffect, useRef, type RefObject } from "react";

import { cn } from "@/lib/cn";
import { useDismissibleLayer, type DismissReason } from "@/lib/ui/use-dismissible-layer";

import {
  computeAvailablePopoverHeightAbove,
  computePopoverHorizontalBounds,
  observePopoverBounds,
} from "./popover-bounds";
import {
  slashCommandOptionId,
  type EvaluatedSlashCommand,
  type SlashCommandId,
} from "./slash-commands";

export interface SlashCommandMenuProps {
  open: boolean;
  menuId: string;
  anchorRef: RefObject<HTMLDivElement | null>;
  /** 仅包含输入区节点（`<textarea>`），避免点击输入舱底栏选择器时误判为浮层内部导致双弹层叠加。 */
  dismissAnchorRef: RefObject<HTMLElement | null>;
  items: readonly EvaluatedSlashCommand[];
  highlightedIndex: number;
  onHighlight: (index: number) => void;
  onSelect: (commandId: SlashCommandId) => void;
  onDismiss: (reason: DismissReason) => void;
}

const MIN_MENU_HEIGHT = 96;
const MAX_MENU_HEIGHT = 280;
const MENU_PREFERRED_WIDTH = 440;
const MENU_MIN_WIDTH = 240;

/**
 * 输入舱正上方弹出的斜杠命令说明菜单（T-121）：
 * 复用 `popover-bounds.ts` 适配 420px 窄栏与 560px 小窗，接入 `useDismissibleLayer` 优先响应 Escape 与外部点击。
 */
export function SlashCommandMenu({
  open,
  menuId,
  anchorRef,
  dismissAnchorRef,
  items,
  highlightedIndex,
  onHighlight,
  onSelect,
  onDismiss,
}: SlashCommandMenuProps) {
  const menuRef = useRef<HTMLDivElement>(null);
  const optionRefs = useRef<Array<HTMLButtonElement | null>>([]);

  useDismissibleLayer({
    open,
    refs: [dismissAnchorRef, menuRef],
    onDismiss,
  });

  useLayoutEffect(() => {
    const menu = menuRef.current;
    const anchor = anchorRef.current;
    if (!open || !menu) return;
    const update = () => {
      const maxHeight = computeAvailablePopoverHeightAbove(
        anchor,
        MIN_MENU_HEIGHT,
        MAX_MENU_HEIGHT,
      );
      menu.style.maxHeight = maxHeight !== null ? `${maxHeight}px` : "";
      const anchorWidth = anchor?.getBoundingClientRect().width ?? 0;
      const preferredWidth =
        anchorWidth > 0
          ? Math.min(MENU_PREFERRED_WIDTH, Math.floor(anchorWidth))
          : MENU_PREFERRED_WIDTH;
      const horiz = computePopoverHorizontalBounds(anchor, preferredWidth, {
        minWidth: Math.min(MENU_MIN_WIDTH, preferredWidth),
      });
      menu.style.width = horiz !== null ? `${horiz.width}px` : "";
      menu.style.left = horiz !== null ? `${horiz.left}px` : "";
    };
    const cleanup = observePopoverBounds(anchor, update);
    return () => {
      cleanup();
      menu.style.maxHeight = "";
      menu.style.width = "";
      menu.style.left = "";
    };
  }, [open, anchorRef]);

  useEffect(() => {
    if (!open || highlightedIndex < 0) return;
    const target = optionRefs.current[highlightedIndex];
    if (target && typeof target.scrollIntoView === "function") {
      target.scrollIntoView({ block: "nearest" });
    }
  }, [open, highlightedIndex]);

  if (!open) return null;

  return (
    <div
      ref={menuRef}
      id={menuId}
      data-slash-command-menu
      className="absolute bottom-full left-0 z-20 mb-2 w-[440px] max-w-[calc(100vw-3rem)] overflow-y-auto rounded-md bg-surface-raised p-1.5 shadow-popover"
    >
      {items.length === 0 ? (
        <p role="status" className="px-2.5 py-2 text-meta text-fg-secondary">
          未找到匹配的命令
        </p>
      ) : (
        <div role="listbox" aria-label="斜杠命令" className="space-y-0.5">
          {items.map((item, index) => {
            const highlighted = !item.disabled && index === highlightedIndex;
            return (
              <button
                key={item.definition.id}
                id={slashCommandOptionId(menuId, item.definition.id)}
                ref={(el) => {
                  optionRefs.current[index] = el;
                }}
                type="button"
                role="option"
                aria-selected={highlighted}
                aria-disabled={item.disabled || undefined}
                onMouseDown={(event) => event.preventDefault()}
                onMouseEnter={() => {
                  if (!item.disabled) onHighlight(index);
                }}
                onClick={() => {
                  if (!item.disabled) onSelect(item.definition.id);
                }}
                className={cn(
                  "flex w-full flex-col gap-0.5 rounded-sm px-2.5 py-2 text-left transition-colors duration-140 ease-apple focus-visible:ring-2 focus-visible:ring-accent focus-visible:outline-none",
                  item.disabled
                    ? "cursor-default opacity-60"
                    : highlighted
                      ? "bg-fill-selected text-fg"
                      : "text-fg hover:bg-fill-hover",
                )}
              >
                <div className="flex min-w-0 flex-wrap items-baseline justify-between gap-x-2 gap-y-0.5">
                  <div className="flex min-w-0 items-baseline gap-1.5">
                    <span className="font-mono text-ui font-medium text-fg">
                      {item.definition.command}
                    </span>
                    {item.definition.argPlaceholder && (
                      <span className="truncate text-meta text-fg-secondary">
                        {item.definition.argPlaceholder}
                      </span>
                    )}
                  </div>
                  {item.disabled && item.availability.disabledReason && (
                    <span className="shrink-0 text-meta text-fg-secondary">
                      {item.availability.disabledReason}
                    </span>
                  )}
                </div>
                <p className="text-meta text-fg-secondary">{item.definition.description}</p>
              </button>
            );
          })}
        </div>
      )}
    </div>
  );
}
