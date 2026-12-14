import Eraser from "~icons/lucide/eraser";
import Plus from "~icons/lucide/plus";
import X from "~icons/lucide/x";
import { useRef, type KeyboardEvent } from "react";

import { cn } from "@/lib/cn";
import { Button } from "@/lib/ui/button";
import { TerminalShellIcon } from "@/shared/terminal-shell-icon";
import type { TerminalSessionDto } from "@/types/ipc-terminal";

import { formatTerminalTabTitle, shellShortLabel } from "./terminal-view-model";

export interface TerminalHeaderProps {
  isDesktop: boolean;
  terminals: readonly TerminalSessionDto[];
  activeTerminalId: string | null;
  workspaceRoot?: string | null;
  creating: boolean;
  onSelect: (terminalId: string) => void;
  onCreate: () => void;
  onClear: () => void;
  onClose: (terminalId: string) => void;
}

function describeTerminalStatus(session: TerminalSessionDto): string | null {
  if (session.awaitingInput) return "等待输入";
  if (session.commandState.kind === "running") return "运行中";
  if (session.commandState.kind === "exited") {
    return `已退出（${session.commandState.exitCode}）`;
  }
  return null;
}

function TerminalStatusDot({ session }: { session: TerminalSessionDto }) {
  // 待输入仅在命令运行期出现，优先级高于普通运行中呼吸点，避免运行态遮盖琥珀等待输入提示。
  if (session.awaitingInput) {
    return (
      <span
        aria-label="等待输入"
        title="等待输入"
        className="size-1.5 shrink-0 rounded-full bg-warning"
      />
    );
  }
  if (session.commandState.kind === "running") {
    return (
      <span
        aria-label="运行中"
        title="运行中"
        className="size-1.5 shrink-0 rounded-full bg-accent dot-accent-halo animate-breathe"
      />
    );
  }
  if (session.commandState.kind === "exited") {
    const label = `已退出（${session.commandState.exitCode}）`;
    return (
      <span
        aria-label={label}
        title={label}
        className="size-1.5 shrink-0 rounded-full bg-border-strong"
      />
    );
  }
  return null;
}

// 36px 终端面板头（与终端主体共用 bg-terminal-bg 一体化底色，ADR-0026 第 1、5 节）：
// 仅承载全局人类交互终端标签，工作区同目录不重复印目录名，选中标签采用实体抬升卡面，右侧仅保留清屏与新建。
export function TerminalHeader({
  isDesktop,
  terminals,
  activeTerminalId,
  workspaceRoot = null,
  creating,
  onSelect,
  onCreate,
  onClear,
  onClose,
}: TerminalHeaderProps) {
  const tabRefs = useRef<Array<HTMLButtonElement | null>>([]);

  function handleTabKeyDown(event: KeyboardEvent<HTMLButtonElement>, index: number) {
    if (terminals.length <= 1) return;
    let nextIndex: number | null = null;
    if (event.key === "ArrowRight") nextIndex = (index + 1) % terminals.length;
    else if (event.key === "ArrowLeft") nextIndex = (index - 1 + terminals.length) % terminals.length;
    else if (event.key === "Home") nextIndex = 0;
    else if (event.key === "End") nextIndex = terminals.length - 1;
    if (nextIndex === null) return;
    event.preventDefault();
    const target = terminals[nextIndex];
    if (!target) return;
    onSelect(target.terminalId);
    tabRefs.current[nextIndex]?.focus();
  }

  return (
    <div className="flex min-w-0 flex-1 items-center gap-1.5 overflow-hidden">
      {terminals.length > 0 ? (
        <div
          role="tablist"
          aria-label="终端标签"
          className="flex min-w-0 flex-1 items-center gap-1 overflow-x-auto py-0.5"
        >
          {terminals.map((session, index) => {
            const selected = session.terminalId === activeTerminalId;
            const title = formatTerminalTabTitle(session, { workspaceRoot });
            const statusText = describeTerminalStatus(session);
            const tooltip = [shellShortLabel(session.shellKind), session.cwd || title, statusText]
              .filter((part): part is string => Boolean(part))
              .join(" · ");
            return (
              <div
                key={session.terminalId}
                data-terminal-tab={session.terminalId}
                className={cn(
                  "group flex h-6 max-w-[164px] shrink-0 items-center rounded-xs transition-colors duration-140",
                  selected
                    ? "bg-surface-raised text-fg shadow-card"
                    : "text-fg-secondary hover:bg-fill-hover hover:text-fg",
                )}
              >
                <button
                  ref={(el) => {
                    tabRefs.current[index] = el;
                  }}
                  type="button"
                  role="tab"
                  aria-selected={selected}
                  tabIndex={selected ? 0 : -1}
                  title={tooltip}
                  onClick={() => onSelect(session.terminalId)}
                  onKeyDown={(event) => handleTabKeyDown(event, index)}
                  className="flex h-full min-w-0 flex-1 items-center gap-1 rounded-l-xs pl-1.5 pr-0.5 text-meta focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-accent"
                >
                  <TerminalShellIcon shell={session.shellKind} size={12} />
                  <span className="truncate font-medium">{title}</span>
                  <TerminalStatusDot session={session} />
                </button>
                <button
                  type="button"
                  aria-label={`关闭终端 ${title}`}
                  title={`关闭终端 ${title}`}
                  onClick={(event) => {
                    event.stopPropagation();
                    onClose(session.terminalId);
                  }}
                  className={cn(
                    "mr-0.5 inline-flex size-5 shrink-0 items-center justify-center rounded-xs text-fg-secondary transition-opacity duration-140 hover:bg-fill-active hover:text-fg focus-visible:opacity-100 focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-accent",
                    selected
                      ? "opacity-70 hover:opacity-100"
                      : "opacity-0 group-hover:opacity-70 group-focus-within:opacity-70 hover:opacity-100",
                  )}
                >
                  <X size={11} strokeWidth={1.7} aria-hidden />
                </button>
              </div>
            );
          })}
        </div>
      ) : (
        <span className="min-w-0 flex-1 truncate px-1 text-meta font-medium text-fg-secondary">
          终端
        </span>
      )}

      <div className="flex shrink-0 items-center gap-0.5">
        <Button
          size="icon-sm"
          aria-label="清空终端屏幕"
          title="清空终端屏幕"
          disabled={!isDesktop || activeTerminalId === null}
          onClick={onClear}
        >
          <Eraser size={13} strokeWidth={1.6} aria-hidden />
        </Button>
        <Button
          size="icon-sm"
          aria-label="新建终端"
          title="新建终端"
          disabled={!isDesktop || creating}
          onClick={onCreate}
        >
          <Plus size={14} strokeWidth={1.7} aria-hidden />
        </Button>
      </div>
    </div>
  );
}
