import { FolderOpen, X } from "lucide-react";
import { useEffect, useId, useRef, useState, type KeyboardEvent } from "react";

import { Button } from "@/lib/ui/button";
import type { IpcError } from "@/types/chat";

export interface WorkspacePickerProps {
  isDesktop: boolean;
  workspaceRoot: string | null;
  disabled: boolean;
  saving: boolean;
  error: IpcError | null;
  onPickDirectory: () => Promise<boolean>;
  onApplyPath: (path: string) => Promise<boolean>;
  onClearWorkspace: () => Promise<boolean>;
  onClearError: () => void;
}

function workspaceBasename(path: string): string {
  const normalized = path.replace(/[\\/]+$/, "");
  if (normalized.length === 0) return path;
  const parts = normalized.split(/[\\/]/);
  return parts[parts.length - 1] || path;
}

// 输入舱左侧轻量工作区触发器与 shadow-popover 弹层（ADR-0012 第 3、5 节）。
// 运行态禁用；浏览器预览禁用绑定动作并给出明确说明，不触发原生 dialog 插件。
export function WorkspacePicker({
  isDesktop,
  workspaceRoot,
  disabled,
  saving,
  error,
  onPickDirectory,
  onApplyPath,
  onClearWorkspace,
  onClearError,
}: WorkspacePickerProps) {
  const [open, setOpen] = useState(false);
  const [prevDisabled, setPrevDisabled] = useState(disabled);
  const [manualPath, setManualPath] = useState(workspaceRoot ?? "");
  const containerRef = useRef<HTMLDivElement>(null);
  const dialogId = useId();
  const titleId = useId();

  // 进入运行态/禁用态时同步复位 open，避免流式结束后未关闭的浮层意外自动弹出。
  if (disabled !== prevDisabled) {
    setPrevDisabled(disabled);
    if (disabled && open) {
      setOpen(false);
    }
  }
  const effectiveOpen = open && !disabled;

  useEffect(() => {
    if (!effectiveOpen) return;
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
  }, [effectiveOpen]);

  function handleToggle() {
    if (disabled) return;
    setOpen((prev) => {
      const next = !prev;
      if (next) {
        setManualPath(workspaceRoot ?? "");
        onClearError();
      }
      return next;
    });
  }

  async function handlePickNative() {
    if (!isDesktop || disabled || saving) return;
    const ok = await onPickDirectory();
    if (ok) {
      setOpen(false);
    }
  }

  async function handleApplyManual() {
    const trimmed = manualPath.trim();
    if (!isDesktop || disabled || saving || trimmed === "") return;
    const ok = await onApplyPath(trimmed);
    if (ok) {
      setOpen(false);
    }
  }

  async function handleClear() {
    if (!isDesktop || disabled || saving) return;
    const ok = await onClearWorkspace();
    if (ok) {
      setManualPath("");
      setOpen(false);
    }
  }

  function handleInputKeyDown(event: KeyboardEvent<HTMLInputElement>) {
    if (event.key === "Enter") {
      event.preventDefault();
      event.stopPropagation();
      void handleApplyManual();
    }
  }

  const triggerLabel = workspaceRoot
    ? workspaceBasename(workspaceRoot)
    : isDesktop
      ? "绑定工作区"
      : "工作区不可用";

  return (
    <div ref={containerRef} className="relative">
      <Button
        aria-label={workspaceRoot ? `当前工作区：${workspaceRoot}` : "绑定会话工作区"}
        aria-expanded={effectiveOpen}
        aria-controls={effectiveOpen ? dialogId : undefined}
        aria-haspopup="dialog"
        title={workspaceRoot ?? (isDesktop ? "未绑定工作区" : "浏览器预览模式下工作区不可用")}
        disabled={disabled || saving}
        className="h-7 max-w-[200px] gap-1.5 px-2"
        onClick={handleToggle}
      >
        <FolderOpen size={14} strokeWidth={1.6} aria-hidden className="shrink-0" />
        <span className="truncate">{triggerLabel}</span>
      </Button>

      {effectiveOpen && (
        <div
          id={dialogId}
          role="dialog"
          aria-labelledby={titleId}
          className="absolute bottom-full left-0 z-20 mb-2 w-[340px] max-w-[calc(100vw-3rem)] rounded-md bg-surface-raised p-3 shadow-popover"
        >
          <div className="flex items-center justify-between gap-2">
            <h2 id={titleId} className="text-ui font-medium text-fg">
              会话工作区
            </h2>
            <Button
              aria-label="关闭工作区面板"
              className="size-6 rounded-xs"
              onClick={() => setOpen(false)}
            >
              <X size={14} strokeWidth={1.6} aria-hidden />
            </Button>
          </div>

          {workspaceRoot ? (
            <p className="mt-1.5 break-all rounded-sm bg-surface-subtle px-2.5 py-1.5 font-mono text-meta text-fg">
              {workspaceRoot}
            </p>
          ) : (
            <p className="mt-1.5 text-meta text-fg-secondary">
              未绑定工作区，当前会话仅纯对话，不启用本地文件与终端工具。
            </p>
          )}

          {!isDesktop ? (
            <p
              role="status"
              className="mt-2.5 rounded-sm bg-surface-subtle px-2.5 py-2 text-meta text-fg-secondary"
            >
              当前为浏览器预览模式，选择或绑定本地工作区仅在桌面应用中可用。
            </p>
          ) : (
            <div className="mt-2.5 space-y-2">
              <Button
                variant="outline"
                className="h-8 w-full justify-center gap-1.5 px-3"
                disabled={saving}
                onClick={() => void handlePickNative()}
              >
                <FolderOpen size={14} strokeWidth={1.6} aria-hidden />
                <span>选择本地文件夹</span>
              </Button>

              <div className="flex items-center gap-1.5">
                <input
                  type="text"
                  aria-label="工作区目录路径"
                  value={manualPath}
                  disabled={saving}
                  onChange={(event) => setManualPath(event.target.value)}
                  onKeyDown={handleInputKeyDown}
                  placeholder="或输入本地目录绝对路径"
                  className="h-8 min-w-0 flex-1 rounded-sm border border-border-strong bg-surface-canvas px-2.5 font-mono text-meta text-fg placeholder:text-fg-tertiary focus-visible:ring-1 focus-visible:ring-accent focus-visible:outline-none"
                />
                <Button
                  variant="ink"
                  className="h-8 shrink-0 px-3"
                  disabled={saving || manualPath.trim() === ""}
                  onClick={() => void handleApplyManual()}
                >
                  绑定
                </Button>
              </div>

              {workspaceRoot && (
                <div className="flex justify-end pt-0.5">
                  <Button
                    className="h-7 px-2 text-danger"
                    disabled={saving}
                    onClick={() => void handleClear()}
                  >
                    解除工作区绑定
                  </Button>
                </div>
              )}
            </div>
          )}

          {error && (
            <div
              role="alert"
              className="mt-2 rounded-sm bg-danger-soft px-2.5 py-1.5 break-words text-meta text-danger"
            >
              {error.message}
            </div>
          )}
        </div>
      )}
    </div>
  );
}
