import BookOpen from "~icons/lucide/book-open";
import FileText from "~icons/lucide/file-text";
import Terminal from "~icons/lucide/terminal";
import { useEffect, useLayoutEffect, useMemo, useRef, type RefObject } from "react";

import { cn } from "@/lib/cn";
import { useDismissibleLayer, type DismissReason } from "@/lib/ui/use-dismissible-layer";

import { computeAvailablePopoverHeightAbove, observePopoverBounds } from "./popover-bounds";
import {
  slashMenuOptionId,
  type SlashMenuGroup,
  type SlashMenuGroupKey,
  type SlashMenuItem,
} from "./slash-menu-builder";

export interface SlashCommandMenuProps {
  open: boolean;
  menuId: string;
  anchorRef: RefObject<HTMLDivElement | null>;
  /** 仅包含输入区节点（`<textarea>`），避免点击输入舱底栏选择器时误判为浮层内部导致双弹层叠加。 */
  dismissAnchorRef: RefObject<HTMLElement | null>;
  groups: readonly SlashMenuGroup[];
  items: readonly SlashMenuItem[];
  highlightedIndex: number;
  onHighlight: (index: number) => void;
  onSelect: (item: SlashMenuItem) => void;
  onDismiss: (reason: DismissReason) => void;
}

const MIN_MENU_HEIGHT = 96;
const MAX_MENU_HEIGHT = 320;

function GroupItemIcon({ kind }: { kind: SlashMenuGroupKey }) {
  if (kind === "template") {
    return (
      <FileText size={14} strokeWidth={1.6} aria-hidden className="shrink-0 text-fg-secondary" />
    );
  }
  if (kind === "skill") {
    return (
      <BookOpen size={14} strokeWidth={1.6} aria-hidden className="shrink-0 text-fg-secondary" />
    );
  }
  return (
    <Terminal size={14} strokeWidth={1.6} aria-hidden className="shrink-0 text-fg-secondary" />
  );
}

/**
 * 输入舱正上方弹出的 `/` 三分组菜单（系统命令 / 快捷模板 / 技能）：
 * 仅渲染有匹配项的分组，复用 `popover-bounds.ts` 约束可用高度并接入 `useDismissibleLayer`。
 */
export function SlashCommandMenu({
  open,
  menuId,
  anchorRef,
  dismissAnchorRef,
  groups,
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
    };
    const cleanup = observePopoverBounds(anchor, update);
    return () => {
      cleanup();
      menu.style.maxHeight = "";
    };
  }, [open, anchorRef]);

  useEffect(() => {
    if (!open || highlightedIndex < 0) return;
    const target = optionRefs.current[highlightedIndex];
    if (target && typeof target.scrollIntoView === "function") {
      target.scrollIntoView({ block: "nearest" });
    }
  }, [open, highlightedIndex]);

  const itemIndexByKey = useMemo(() => {
    const map = new Map<string, number>();
    items.forEach((item, index) => {
      map.set(item.key, index);
    });
    return map;
  }, [items]);

  if (!open) return null;

  return (
    <div
      ref={menuRef}
      id={menuId}
      data-slash-command-menu
      className="absolute inset-x-0 bottom-full z-20 mb-2 overflow-y-auto rounded-md bg-surface-raised p-1 shadow-popover"
    >
      {items.length === 0 ? (
        <p role="status" className="px-2.5 py-1.5 text-meta text-fg-secondary">
          未找到匹配的命令
        </p>
      ) : (
        <div role="listbox" aria-label="斜杠命令" className="space-y-1">
          {groups.map((group, groupIndex) => {
            const groupLabelId = `${menuId}-group-${group.key}`;
            return (
              <div
                key={group.key}
                role="group"
                aria-labelledby={groupLabelId}
                className={groupIndex > 0 ? "border-t border-hairline pt-1" : undefined}
              >
                <div
                  id={groupLabelId}
                  className="px-2.5 py-1 text-meta font-medium text-fg-secondary"
                >
                  {group.label}
                </div>
                <div className="space-y-0.5">
                  {group.items.map((item) => {
                    const flatIndex = itemIndexByKey.get(item.key) ?? -1;
                    const highlighted = !item.disabled && flatIndex === highlightedIndex;
                    const rightHint = item.disabled ? item.disabledReason : item.scopeLabel;
                    return (
                      <button
                        key={item.key}
                        id={slashMenuOptionId(menuId, item)}
                        ref={(el) => {
                          if (flatIndex >= 0) {
                            optionRefs.current[flatIndex] = el;
                          }
                        }}
                        type="button"
                        role="option"
                        title={item.title}
                        aria-selected={highlighted}
                        aria-disabled={item.disabled || undefined}
                        onMouseDown={(event) => event.preventDefault()}
                        onMouseEnter={() => {
                          if (!item.disabled && flatIndex >= 0) onHighlight(flatIndex);
                        }}
                        onClick={() => {
                          if (!item.disabled) onSelect(item);
                        }}
                        className={cn(
                          "flex w-full items-center gap-2 rounded-sm px-2.5 py-1.5 text-left transition-colors duration-140 ease-apple focus-visible:ring-2 focus-visible:ring-accent focus-visible:outline-none",
                          item.disabled
                            ? "cursor-default opacity-60"
                            : highlighted
                              ? "bg-fill-selected text-fg"
                              : "text-fg hover:bg-fill-hover",
                        )}
                      >
                        <GroupItemIcon kind={item.group} />
                        <span className="shrink-0 font-mono text-ui font-medium text-fg">
                          {item.command}
                        </span>
                        {item.description !== "" && (
                          <span className="min-w-0 flex-1 truncate text-meta text-fg-secondary">
                            {item.description}
                          </span>
                        )}
                        {rightHint && (
                          <span className="ml-auto shrink-0 text-meta text-fg-secondary">
                            {rightHint}
                          </span>
                        )}
                      </button>
                    );
                  })}
                </div>
              </div>
            );
          })}
        </div>
      )}
    </div>
  );
}
