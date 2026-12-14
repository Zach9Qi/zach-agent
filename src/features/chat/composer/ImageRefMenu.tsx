import { ImageOff } from "lucide-react";
import { useEffect, useLayoutEffect, useRef, useState, type RefObject } from "react";

import { cn } from "@/lib/cn";
import { useDismissibleLayer, type DismissReason } from "@/lib/ui/use-dismissible-layer";

import { resolvePendingAttachmentUrl } from "../attachments/image-attachments";
import type { PendingImageCandidate } from "./composer-segments";
import { computeAvailablePopoverHeightAbove, observePopoverBounds } from "./popover-bounds";

export interface ImageRefMenuProps {
  open: boolean;
  menuId: string;
  anchorRef: RefObject<HTMLDivElement | null>;
  dismissAnchorRef: RefObject<HTMLElement | null>;
  items: readonly PendingImageCandidate[];
  highlightedIndex: number;
  onHighlight: (index: number) => void;
  onSelect: (attachmentId: string) => void;
  onDismiss: (reason: DismissReason) => void;
}

const MIN_MENU_HEIGHT = 96;
const MAX_MENU_HEIGHT = 240;

function MenuOptionThumb({ item }: { item: PendingImageCandidate }) {
  const [failedUrl, setFailedUrl] = useState<string | null>(null);
  const src = resolvePendingAttachmentUrl(item.attachment);
  if (src === null || failedUrl === src) {
    return (
      <span
        aria-hidden
        className="flex size-7 shrink-0 items-center justify-center rounded-xs border border-hairline bg-surface-subtle text-fg-tertiary"
      >
        <ImageOff size={13} strokeWidth={1.6} aria-hidden />
      </span>
    );
  }
  return (
    <span className="size-7 shrink-0 overflow-hidden rounded-xs border border-hairline bg-surface-subtle">
      <img
        src={src}
        alt=""
        aria-hidden
        onError={() => setFailedUrl(src)}
        className="size-full object-cover"
      />
    </span>
  );
}

/**
 * 输入舱正上方弹出的 `#` 待发图片选择菜单（T-144）：
 * 与 SlashCommandMenu 复用同一高度测量与外部点击/Escape 关闭机制，仅展示当前待发图片。
 */
export function ImageRefMenu({
  open,
  menuId,
  anchorRef,
  dismissAnchorRef,
  items,
  highlightedIndex,
  onHighlight,
  onSelect,
  onDismiss,
}: ImageRefMenuProps) {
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

  if (!open || items.length === 0) return null;

  return (
    <div
      ref={menuRef}
      id={menuId}
      data-image-ref-menu
      className="absolute inset-x-0 bottom-full z-20 mb-2 overflow-y-auto rounded-md bg-surface-raised p-1 shadow-popover"
    >
      <div role="listbox" aria-label="选择待发图片" className="space-y-0.5">
        {items.map((item, index) => {
          const highlighted = index === highlightedIndex;
          return (
            <button
              key={item.attachment.id}
              id={`${menuId}-option-${item.attachment.id}`}
              ref={(el) => {
                optionRefs.current[index] = el;
              }}
              type="button"
              role="option"
              title={`插入${item.label}`}
              aria-selected={highlighted}
              onMouseDown={(event) => event.preventDefault()}
              onMouseEnter={() => onHighlight(index)}
              onClick={() => onSelect(item.attachment.id)}
              className={cn(
                "flex w-full items-center gap-2.5 rounded-sm px-2 py-1.5 text-left transition-colors duration-140 ease-apple focus-visible:ring-2 focus-visible:ring-accent focus-visible:outline-none",
                highlighted ? "bg-fill-selected text-fg" : "text-fg hover:bg-fill-hover",
              )}
            >
              <MenuOptionThumb item={item} />
              <span className="font-mono text-ui font-medium text-fg tabular-nums">
                {item.label}
              </span>
            </button>
          );
        })}
      </div>
    </div>
  );
}
