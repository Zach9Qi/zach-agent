import X from "~icons/lucide/x";
import {
  useEffect,
  useId,
  useRef,
  type FormEvent,
  type ReactNode,
  type RefObject,
} from "react";
import { createPortal } from "react-dom";

import { cn } from "@/lib/cn";

import { Button } from "./button";

export type DialogSize = "sm" | "md" | "lg";

export interface DialogProps {
  open: boolean;
  title: string;
  description?: string;
  size?: DialogSize;
  closeDisabled?: boolean;
  initialFocusRef?: RefObject<HTMLElement | null>;
  headerActions?: ReactNode;
  onClose: () => void;
  onSubmit?: (event: FormEvent<HTMLFormElement>) => void;
  footer?: ReactNode;
  children: ReactNode;
}

const SIZE_CLASSES: Record<DialogSize, string> = {
  sm: "max-w-[420px]",
  md: "max-w-[540px]",
  lg: "max-w-[600px]",
};

const FOCUSABLE_SELECTOR = [
  "a[href]",
  "button:not(:disabled)",
  "input:not(:disabled)",
  "select:not(:disabled)",
  "textarea:not(:disabled)",
  '[tabindex]:not([tabindex="-1"])',
].join(", ");

function getFocusableElements(container: HTMLElement): HTMLElement[] {
  return [...container.querySelectorAll<HTMLElement>(FOCUSABLE_SELECTOR)].filter((el) => {
    if (el.hasAttribute("disabled")) return false;
    if (el.closest("[hidden], [aria-hidden='true']")) return false;
    return true;
  });
}

// 统一居中模态对话框原语（docs/design/patterns.md 第 7 节）：
// 使用 z-40（低于 Select Portal 的 z-50）并在冒泡阶段响应 Escape，确保弹层菜单先于对话框关闭；
// 顶栏与底栏固定、主体内容在最大视口高度内滚动，适配 560px 最小窗口高度。
export function Dialog({
  open,
  title,
  description,
  size = "md",
  closeDisabled = false,
  initialFocusRef,
  headerActions,
  onClose,
  onSubmit,
  footer,
  children,
}: DialogProps) {
  const titleId = useId();
  const descriptionId = useId();

  const panelRef = useRef<HTMLDivElement>(null);
  const bodyRef = useRef<HTMLDivElement>(null);
  const previousFocusRef = useRef<HTMLElement | null>(null);
  const backdropPointerDownRef = useRef(false);
  const onCloseRef = useRef(onClose);
  const closeDisabledRef = useRef(closeDisabled);
  const initialFocusRefHolder = useRef(initialFocusRef);

  useEffect(() => {
    onCloseRef.current = onClose;
    closeDisabledRef.current = closeDisabled;
    initialFocusRefHolder.current = initialFocusRef;
  });

  useEffect(() => {
    if (!open) return;

    previousFocusRef.current =
      document.activeElement instanceof HTMLElement ? document.activeElement : null;

    const prevOverflow = document.body.style.overflow;
    document.body.style.overflow = "hidden";

    const focusTarget = (): HTMLElement | null => {
      const explicit = initialFocusRefHolder.current?.current;
      if (explicit && !explicit.hasAttribute("disabled")) {
        return explicit;
      }
      const bodyFirst = bodyRef.current ? getFocusableElements(bodyRef.current)[0] : undefined;
      if (bodyFirst) return bodyFirst;
      const panelFirst = panelRef.current ? getFocusableElements(panelRef.current)[0] : undefined;
      return panelFirst ?? panelRef.current;
    };

    focusTarget()?.focus();

    const handleKeyDown = (event: KeyboardEvent) => {
      if (event.key === "Escape") {
        // Select 等浮层在捕获阶段先消费 Escape，冒泡阶段仅在未被消费时关闭对话框。
        if (event.defaultPrevented) return;
        event.preventDefault();
        event.stopPropagation();
        if (!closeDisabledRef.current) {
          onCloseRef.current();
        }
        return;
      }

      if (event.key !== "Tab") return;
      const panel = panelRef.current;
      if (!panel) return;
      const focusable = getFocusableElements(panel);
      if (focusable.length === 0) {
        event.preventDefault();
        panel.focus();
        return;
      }

      const first = focusable[0];
      const last = focusable[focusable.length - 1];
      if (!first || !last) return;

      const active = document.activeElement;
      const insidePanel = active instanceof Node && panel.contains(active);
      if (event.shiftKey) {
        if (!insidePanel || active === first || active === panel) {
          event.preventDefault();
          last.focus();
        }
      } else if (!insidePanel || active === last) {
        event.preventDefault();
        first.focus();
      }
    };

    window.addEventListener("keydown", handleKeyDown);
    return () => {
      window.removeEventListener("keydown", handleKeyDown);
      document.body.style.overflow = prevOverflow;
      const prev = previousFocusRef.current;
      previousFocusRef.current = null;
      if (prev && prev.isConnected && !prev.hasAttribute("disabled")) {
        prev.focus();
      }
    };
  }, [open]);

  if (!open) return null;

  const contentLayout = (
    <>
      <div ref={bodyRef} className="min-h-0 flex-1 overflow-y-auto px-5 py-4">
        {children}
      </div>
      {footer && (
        <div className="shrink-0 border-t border-hairline px-5 py-3">{footer}</div>
      )}
    </>
  );

  return createPortal(
    <div
      onMouseDown={(event) => {
        backdropPointerDownRef.current = event.target === event.currentTarget;
      }}
      onClick={(event) => {
        if (
          !closeDisabled &&
          backdropPointerDownRef.current &&
          event.target === event.currentTarget
        ) {
          onClose();
        }
        backdropPointerDownRef.current = false;
      }}
      className="fixed inset-0 z-40 flex items-center justify-center bg-surface-scrim p-4"
    >
      <div
        ref={panelRef}
        role="dialog"
        aria-modal="true"
        aria-labelledby={titleId}
        aria-describedby={description ? descriptionId : undefined}
        tabIndex={-1}
        className={cn(
          "flex max-h-[min(680px,calc(100vh-32px))] w-full flex-col overflow-hidden rounded-lg bg-surface-raised text-fg shadow-popover outline-none",
          SIZE_CLASSES[size],
        )}
      >
        <div
          className={cn(
            "flex shrink-0 justify-between gap-3 border-b border-hairline px-5 py-4",
            description ? "items-start" : "items-center",
          )}
        >
          <div className="min-w-0 flex-1">
            <h2 id={titleId} className="truncate text-heading text-fg">
              {title}
            </h2>
            {description && (
              <p id={descriptionId} className="mt-1 text-meta text-fg-secondary">
                {description}
              </p>
            )}
          </div>
          <div className="flex shrink-0 items-center gap-1">
            {headerActions}
            <Button
              variant="plain"
              size="icon-md"
              aria-label="关闭对话框"
              title="关闭"
              disabled={closeDisabled}
              className="shrink-0"
              onClick={() => {
                if (!closeDisabled) {
                  onClose();
                }
              }}
            >
              <X size={16} strokeWidth={1.6} aria-hidden />
            </Button>
          </div>
        </div>

        {onSubmit ? (
          <form
            noValidate
            onSubmit={(event) => {
              // 桌面端模态表单提交统一阻止浏览器原生导航刷新，避免调用方遗漏 preventDefault 时重载整页。
              event.preventDefault();
              onSubmit(event);
            }}
            className="flex min-h-0 flex-1 flex-col"
          >
            {contentLayout}
          </form>
        ) : (
          <div className="flex min-h-0 flex-1 flex-col">{contentLayout}</div>
        )}
      </div>
    </div>,
    document.body,
  );
}
