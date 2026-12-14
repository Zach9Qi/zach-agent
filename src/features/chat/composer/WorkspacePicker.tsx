import Check from "~icons/lucide/check";
import ChevronDown from "~icons/lucide/chevron-down";
import Folder from "~icons/lucide/folder";
import FolderOpen from "~icons/lucide/folder-open";
import ShieldCheck from "~icons/lucide/shield-check";
import X from "~icons/lucide/x";
import { useEffect, useId, useLayoutEffect, useMemo, useRef, useState } from "react";

import { Button } from "@/lib/ui/button";
import { Switch } from "@/lib/ui/switch";
import { useDismissibleLayer } from "@/lib/ui/use-dismissible-layer";
import { workspaceBasename } from "@/lib/workspace-path";
import { normalizeIpcError } from "@/services/chat";
import { formatContentTrustLabel, resolveWorkspaceContentTrust } from "@/shared/workspace-trust";
import type { IpcError } from "@/types/ipc-common";
import type {
  SecurityPolicyDto,
  SetWorkspaceContentTrustInput,
  WorkspaceContentTrust,
} from "@/types/ipc-policy";

import {
  computeAvailablePopoverHeightAbove,
  computePopoverHorizontalBounds,
  observePopoverBounds,
} from "./popover-bounds";

export interface WorkspacePickerProps {
  isDesktop: boolean;
  active?: boolean;
  workspaceRoot: string | null;
  recentWorkspaces?: readonly string[];
  disabled: boolean;
  saving: boolean;
  error: IpcError | null;
  securityPolicy?: SecurityPolicyDto | null;
  onPickDirectory: () => Promise<boolean>;
  onSelectWorkspace?: (path: string) => Promise<boolean>;
  onClearWorkspace: () => Promise<boolean>;
  onClearError: () => void;
  onSetContentTrust?: (
    input: SetWorkspaceContentTrustInput,
  ) => Promise<SecurityPolicyDto> | Promise<void>;
}

const MAX_WORKSPACE_POPOVER_HEIGHT = 360;
const MIN_WORKSPACE_POPOVER_HEIGHT = 180;
const WORKSPACE_POPOVER_PREFERRED_WIDTH = 320;

interface WorkspacePickerContentProps extends WorkspacePickerProps {
  suppressed: boolean;
}

function WorkspacePickerContent({
  isDesktop,
  suppressed,
  workspaceRoot,
  recentWorkspaces = [],
  disabled,
  saving,
  error,
  securityPolicy,
  onPickDirectory,
  onSelectWorkspace,
  onClearWorkspace,
  onClearError,
  onSetContentTrust,
}: WorkspacePickerContentProps) {
  const [open, setOpen] = useState(false);
  const [trustSaving, setTrustSaving] = useState(false);
  const [trustError, setTrustError] = useState<IpcError | null>(null);
  const [optimisticTrust, setOptimisticTrust] = useState<{
    root: string;
    decision: WorkspaceContentTrust;
  } | null>(null);
  const containerRef = useRef<HTMLDivElement>(null);
  const triggerRef = useRef<HTMLButtonElement>(null);
  const dialogRef = useRef<HTMLDivElement>(null);
  const mountedRef = useRef(true);
  const dialogId = useId();
  const titleId = useId();

  useEffect(() => {
    mountedRef.current = true;
    return () => {
      mountedRef.current = false;
    };
  }, []);

  const effectiveOpen = open && !suppressed;

  useLayoutEffect(() => {
    const dialog = dialogRef.current;
    if (!effectiveOpen || !dialog) return;
    const update = () => {
      const maxHeight = computeAvailablePopoverHeightAbove(
        triggerRef.current,
        MIN_WORKSPACE_POPOVER_HEIGHT,
        MAX_WORKSPACE_POPOVER_HEIGHT,
      );
      dialog.style.maxHeight = maxHeight !== null ? `${maxHeight}px` : "";
      const horiz = computePopoverHorizontalBounds(
        containerRef.current,
        WORKSPACE_POPOVER_PREFERRED_WIDTH,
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

  const selectableWorkspaces = useMemo(() => {
    const seen = new Set<string>();
    const list: string[] = [];
    if (workspaceRoot) {
      seen.add(workspaceRoot);
      list.push(workspaceRoot);
    }
    for (const item of recentWorkspaces) {
      if (item && !seen.has(item)) {
        seen.add(item);
        list.push(item);
      }
    }
    return list;
  }, [recentWorkspaces, workspaceRoot]);

  useDismissibleLayer({
    open: effectiveOpen,
    refs: [containerRef],
    onDismiss: () => setOpen(false),
  });

  function handleToggle() {
    if (suppressed) return;
    setOpen((prev) => {
      const next = !prev;
      if (next) {
        onClearError();
        setTrustError(null);
      }
      return next;
    });
  }

  async function handleToggleContentTrust(nextDecision: WorkspaceContentTrust) {
    if (
      !isDesktop ||
      disabled ||
      saving ||
      trustSaving ||
      workspaceRoot === null ||
      !onSetContentTrust
    ) {
      return;
    }
    setTrustSaving(true);
    setTrustError(null);
    setOptimisticTrust({ root: workspaceRoot, decision: nextDecision });
    try {
      await onSetContentTrust({ workspaceRoot, decision: nextDecision });
    } catch (err: unknown) {
      if (mountedRef.current) {
        setTrustError(normalizeIpcError(err));
      }
    } finally {
      if (mountedRef.current) {
        setOptimisticTrust(null);
        setTrustSaving(false);
      }
    }
  }

  async function handlePickNative() {
    if (!isDesktop || disabled || saving) return;
    const ok = await onPickDirectory();
    if (ok) {
      setOpen(false);
    }
  }

  async function handleSelectExisting(path: string) {
    if (!isDesktop || disabled || saving) return;
    if (path === workspaceRoot) {
      setOpen(false);
      return;
    }
    if (!onSelectWorkspace) return;
    const ok = await onSelectWorkspace(path);
    if (ok) {
      setOpen(false);
    }
  }

  async function handleClear() {
    if (!isDesktop || disabled || saving) return;
    if (workspaceRoot === null) {
      setOpen(false);
      return;
    }
    const ok = await onClearWorkspace();
    if (ok) {
      setOpen(false);
    }
  }

  const triggerLabel = workspaceRoot
    ? workspaceBasename(workspaceRoot)
    : isDesktop
      ? "无工作区"
      : "工作区不可用";

  const contentTrustStatus = resolveWorkspaceContentTrust(securityPolicy, workspaceRoot);
  const activeOptimisticDecision =
    optimisticTrust && workspaceRoot !== null && optimisticTrust.root === workspaceRoot
      ? optimisticTrust.decision
      : undefined;
  const resolvedDecision: WorkspaceContentTrust | undefined =
    activeOptimisticDecision ??
    (contentTrustStatus.status === "trusted"
      ? "trusted"
      : contentTrustStatus.status === "untrusted"
        ? "untrusted"
        : undefined);
  const showContentTrustSection =
    isDesktop && workspaceRoot !== null && securityPolicy !== undefined && onSetContentTrust !== undefined;
  const contentTrustBusy = saving || trustSaving;

  return (
    <div ref={containerRef} className="relative min-w-0 max-w-[200px]">
      <Button
        ref={triggerRef}
        size="sm"
        aria-label={workspaceRoot ? `当前工作区：${workspaceRoot}` : "绑定会话工作区"}
        aria-expanded={effectiveOpen}
        aria-controls={effectiveOpen ? dialogId : undefined}
        aria-haspopup="dialog"
        title={
          workspaceRoot ??
          (isDesktop ? "未绑定工作区（仅纯对话）" : "浏览器预览模式下工作区不可用")
        }
        disabled={disabled || saving}
        className={`max-w-full min-w-0 gap-1.5 border border-hairline bg-surface-subtle px-2 hover:border-border-strong hover:bg-fill-hover ${
          workspaceRoot ? "text-fg" : "text-fg-secondary"
        }`}
        onClick={handleToggle}
      >
        {workspaceRoot ? (
          <FolderOpen size={14} strokeWidth={1.7} aria-hidden className="shrink-0 text-accent" />
        ) : (
          <Folder size={14} strokeWidth={1.6} aria-hidden className="shrink-0" />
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
          className="absolute bottom-full left-0 z-20 mb-2 flex w-[320px] max-w-[calc(100vw-3rem)] flex-col overflow-hidden rounded-md bg-surface-raised p-2 shadow-popover"
        >
          <div className="flex shrink-0 items-center justify-between gap-2 px-1.5 pb-1.5">
            <h2 id={titleId} className="text-ui font-medium text-fg">
              会话工作区
            </h2>
            <Button
              size="icon-sm"
              aria-label="关闭工作区面板"
              title="关闭"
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
              当前为浏览器预览模式，选择或绑定本地工作区仅在桌面应用中可用。
            </p>
          ) : (
            <>
              <ul
                aria-label="工作区选项"
                className="min-h-0 flex-1 space-y-0.5 overflow-y-auto px-0.5 py-0.5"
              >
                <li>
                  <button
                    type="button"
                    disabled={saving}
                    onClick={() => void handleClear()}
                    className={`flex w-full items-center justify-between gap-2 rounded-sm px-2 py-1.5 text-left transition-colors duration-140 ease-apple focus-visible:ring-2 focus-visible:ring-accent focus-visible:outline-none disabled:opacity-50 ${
                      workspaceRoot === null
                        ? "bg-fill-selected text-fg"
                        : "text-fg hover:bg-fill-hover"
                    }`}
                  >
                    <div className="min-w-0 flex-1">
                      <div className={`text-ui ${workspaceRoot === null ? "font-medium" : ""}`}>
                        不使用工作区
                      </div>
                    </div>
                    {workspaceRoot === null && (
                      <Check
                        size={14}
                        strokeWidth={1.6}
                        aria-hidden
                        className="shrink-0 text-fg"
                      />
                    )}
                  </button>
                </li>

                {selectableWorkspaces.map((path) => {
                  const selected = path === workspaceRoot;
                  return (
                    <li key={path}>
                      <button
                        type="button"
                        disabled={saving}
                        title={path}
                        onClick={() => void handleSelectExisting(path)}
                        className={`flex w-full items-center justify-between gap-2 rounded-sm px-2 py-1.5 text-left transition-colors duration-140 ease-apple focus-visible:ring-2 focus-visible:ring-accent focus-visible:outline-none disabled:opacity-50 ${
                          selected
                            ? "bg-fill-selected text-fg"
                            : "text-fg hover:bg-fill-hover"
                        }`}
                      >
                        <FolderOpen
                          size={14}
                          strokeWidth={1.6}
                          aria-hidden
                          className="shrink-0 text-fg-secondary"
                        />
                        <div className="min-w-0 flex-1">
                          <div className={`truncate text-ui ${selected ? "font-medium" : ""}`}>
                            {workspaceBasename(path)}
                          </div>
                          <div className="truncate font-mono text-meta text-fg-secondary">
                            {path}
                          </div>
                        </div>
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

              {error && (
                <div
                  role="alert"
                  className="mt-1.5 rounded-sm bg-danger-soft px-2.5 py-1.5 break-words text-meta text-danger"
                >
                  {error.message}
                </div>
              )}

              {showContentTrustSection && workspaceRoot !== null && (
                <div className="mt-1.5 border-t border-hairline px-1.5 pt-2 pb-1">
                  <div className="flex items-center justify-between gap-2">
                    <div className="flex min-w-0 flex-1 items-center gap-2">
                      <ShieldCheck
                        size={14}
                        strokeWidth={1.6}
                        aria-hidden
                        className={
                          resolvedDecision === "trusted"
                            ? "shrink-0 text-accent"
                            : "shrink-0 text-fg-secondary"
                        }
                      />
                      <div className="min-w-0 flex-1">
                        <div className="truncate text-ui text-fg">信任工作区内容</div>
                        <div className="text-meta text-fg-secondary">
                          {contentTrustStatus.status === "loading" && !activeOptimisticDecision
                            ? "正在读取状态…"
                            : formatContentTrustLabel(resolvedDecision)}
                        </div>
                      </div>
                    </div>
                    <Switch
                      checked={resolvedDecision === "trusted"}
                      disabled={
                        contentTrustBusy ||
                        (contentTrustStatus.status === "loading" && !activeOptimisticDecision)
                      }
                      aria-label={`信任工作区内容：${workspaceBasename(workspaceRoot)}`}
                      onCheckedChange={(checked) =>
                        void handleToggleContentTrust(checked ? "trusted" : "untrusted")
                      }
                    />
                  </div>
                  {trustError && (
                    <div
                      role="alert"
                      className="mt-1.5 rounded-sm bg-danger-soft px-2.5 py-1.5 break-words text-meta text-danger"
                    >
                      {trustError.message}
                    </div>
                  )}
                </div>
              )}

              <div className="mt-1.5 border-t border-hairline pt-1.5">
                <Button
                  variant="plain"
                  size="md"
                  className="w-full justify-start gap-2 px-2 text-fg-secondary"
                  disabled={saving}
                  onClick={() => void handlePickNative()}
                >
                  <FolderOpen size={14} strokeWidth={1.6} aria-hidden />
                  <span>打开文件夹...</span>
                </Button>
              </div>
            </>
          )}
        </div>
      )}
    </div>
  );
}

// 输入舱底部工作区纯选择器与 shadow-popover 弹层（ADR-0012 第 3、5 节）：
// 仅支持选择“不使用工作区”、历史已选工作区或通过系统原生对话框打开文件夹，不提供手动输入路径。
// 通过 suppressed 键边界在禁用或切离对话页时重置内部浮层状态，避免 render 期同步 setState 及流式结束后意外弹回。
export function WorkspacePicker(props: WorkspacePickerProps) {
  const suppressed = props.disabled || !(props.active ?? true);
  return (
    <WorkspacePickerContent
      key={suppressed ? "suppressed" : "active"}
      {...props}
      suppressed={suppressed}
    />
  );
}
