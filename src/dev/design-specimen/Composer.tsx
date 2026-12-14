import ArrowUp from "~icons/lucide/arrow-up";
import Check from "~icons/lucide/check";
import ChevronDown from "~icons/lucide/chevron-down";
import Eye from "~icons/lucide/eye";
import Paperclip from "~icons/lucide/paperclip";
import ShieldAlert from "~icons/lucide/shield-alert";
import ShieldCheck from "~icons/lucide/shield-check";
import Square from "~icons/lucide/square";
import X from "~icons/lucide/x";
import { useId, useRef, useState } from "react";

import { cn } from "@/lib/cn";
import { Button } from "@/lib/ui/button";
import { useDismissibleLayer } from "@/lib/ui/use-dismissible-layer";
import type { ApprovalMode } from "@/types/ipc-common";

import { useAutoResizeTextarea } from "./use-auto-resize-textarea";

const SPECIMEN_MODE_META: Record<
  ApprovalMode,
  {
    readonly value: ApprovalMode;
    readonly label: string;
    readonly description: string;
    readonly icon: typeof Eye;
    readonly iconClassName: string;
  }
> = {
  read_only: {
    value: "read_only",
    label: "仅查看",
    description: "只读探索，禁止修改文件与执行命令",
    icon: Eye,
    iconClassName: "text-fg-secondary",
  },
  auto_edit: {
    value: "auto_edit",
    label: "标准协作",
    description: "工作区内读写自动放行，执行命令与越界访问需确认",
    icon: ShieldCheck,
    iconClassName: "text-accent",
  },
  full_auto: {
    value: "full_auto",
    label: "完全自主",
    description: "工作区内自动执行，越界路径仍需确认",
    icon: ShieldAlert,
    iconClassName: "text-warning",
  },
};

const SPECIMEN_MODES = [
  SPECIMEN_MODE_META.read_only,
  SPECIMEN_MODE_META.auto_edit,
  SPECIMEN_MODE_META.full_auto,
] as const;

// 底部悬浮输入舱样板（patterns.md 第 6 节）：展示三档权限模式胶囊、shadow-popover 浮层与仅查看单行提示。
export function Composer() {
  const [text, setText] = useState("");
  const [generating, setGenerating] = useState(false);
  const [mode, setMode] = useState<ApprovalMode>("auto_edit");
  const [modeOpen, setModeOpen] = useState(false);
  const textareaRef = useRef<HTMLTextAreaElement>(null);
  const modeContainerRef = useRef<HTMLDivElement>(null);
  const modeTitleId = useId();
  useAutoResizeTextarea(textareaRef, text);

  useDismissibleLayer({
    open: modeOpen,
    refs: [modeContainerRef],
    onDismiss: () => setModeOpen(false),
  });

  const currentMeta = SPECIMEN_MODE_META[mode];
  const ModeIcon = currentMeta.icon;

  return (
    <form
      onSubmit={(event) => {
        event.preventDefault();
        setText("");
        setGenerating(true);
      }}
      className="rounded-lg bg-surface-raised px-4 pt-3 pb-2.5 shadow-composer focus-within:ring-1 focus-within:ring-accent"
    >
      <textarea
        ref={textareaRef}
        aria-label="输入消息"
        rows={1}
        value={text}
        onChange={(event) => setText(event.target.value)}
        onKeyDown={(event) => {
          if (
            event.key === "Tab" &&
            event.shiftKey &&
            !event.ctrlKey &&
            !event.metaKey &&
            !event.altKey &&
            !event.nativeEvent.isComposing &&
            !modeOpen
          ) {
            event.preventDefault();
            const idx = SPECIMEN_MODES.findIndex((item) => item.value === mode);
            const next = SPECIMEN_MODES[(idx + 1) % SPECIMEN_MODES.length];
            if (next) setMode(next.value);
          }
        }}
        placeholder="描述任务，或用 @ 引用文件"
        className="block max-h-[min(140px,22vh)] min-h-11 w-full resize-none overflow-y-auto bg-transparent text-body text-fg outline-none placeholder:text-fg-tertiary"
      />
      {mode === "read_only" && (
        <p className="mt-1.5 flex items-center gap-1.5 truncate text-meta text-fg-secondary">
          <Eye size={12} strokeWidth={1.6} aria-hidden className="shrink-0" />
          <span className="truncate">仅查看模式：禁止修改文件与执行命令</span>
        </p>
      )}
      <div className="mt-2 flex items-center gap-1.5 border-t border-hairline pt-2">
        <Button size="sm" className="gap-1.5 border border-hairline bg-surface-subtle px-2 text-fg hover:border-border-strong hover:bg-fill-hover">
          默认模型
          <ChevronDown size={14} strokeWidth={1.6} aria-hidden className="text-fg-secondary" />
        </Button>
        <Button
          size="icon-md"
          aria-label="挂载工作区文件"
          className="rounded-sm border border-hairline bg-surface-subtle hover:border-border-strong hover:bg-fill-hover"
        >
          <Paperclip size={15} strokeWidth={1.6} aria-hidden />
        </Button>
        <div ref={modeContainerRef} className="relative">
          <Button
            size="sm"
            aria-label={`权限模式：${currentMeta.label}`}
            aria-expanded={modeOpen}
            aria-haspopup="dialog"
            className="gap-1.5 border border-hairline bg-surface-subtle px-2 text-fg hover:border-border-strong hover:bg-fill-hover"
            onClick={() => setModeOpen((prev) => !prev)}
          >
            <ModeIcon size={14} strokeWidth={1.6} aria-hidden className={currentMeta.iconClassName} />
            <span>{currentMeta.label}</span>
            <ChevronDown size={14} strokeWidth={1.6} aria-hidden className="text-fg-secondary" />
          </Button>
          {modeOpen && (
            <div
              role="dialog"
              aria-labelledby={modeTitleId}
              className="absolute bottom-full left-0 z-20 mb-2 w-[312px] rounded-md bg-surface-raised p-2 shadow-popover"
            >
              <div className="flex items-center justify-between gap-2 px-1.5 pb-1.5">
                <h2 id={modeTitleId} className="text-ui font-medium text-fg">
                  会话权限模式
                </h2>
                <Button size="icon-sm" aria-label="关闭权限模式面板" onClick={() => setModeOpen(false)}>
                  <X size={14} strokeWidth={1.6} aria-hidden />
                </Button>
              </div>
              <div role="radiogroup" aria-label="权限模式选项" className="space-y-0.5 px-0.5 py-0.5">
                {SPECIMEN_MODES.map((option) => {
                  const selected = option.value === mode;
                  const OptionIcon = option.icon;
                  return (
                    <button
                      key={option.value}
                      type="button"
                      role="radio"
                      aria-checked={selected}
                      onClick={() => {
                        setMode(option.value);
                        setModeOpen(false);
                      }}
                      className={cn(
                        "flex w-full items-start justify-between gap-2 rounded-sm px-2 py-1.5 text-left transition-colors duration-140 ease-apple focus-visible:ring-2 focus-visible:ring-accent focus-visible:outline-none",
                        selected ? "bg-fill-selected text-fg" : "text-fg hover:bg-fill-hover",
                      )}
                    >
                      <OptionIcon size={14} strokeWidth={1.6} aria-hidden className={cn("mt-0.5 shrink-0", option.iconClassName)} />
                      <div className="min-w-0 flex-1">
                        <div className={cn("text-ui", selected && "font-medium")}>{option.label}</div>
                        <div className="text-meta text-fg-secondary">{option.description}</div>
                      </div>
                      {selected && <Check size={14} strokeWidth={1.6} aria-hidden className="mt-0.5 shrink-0 text-fg" />}
                    </button>
                  );
                })}
              </div>
            </div>
          )}
        </div>
        {generating ? (
          <Button
            variant="ink"
            aria-label="停止生成"
            className="ml-auto size-8 shrink-0 rounded-full"
            onClick={() => setGenerating(false)}
          >
            <Square size={12} strokeWidth={1.6} aria-hidden className="fill-current" />
          </Button>
        ) : (
          <Button
            type="submit"
            variant="ink"
            aria-label="发送"
            disabled={text.trim() === ""}
            className="ml-auto size-8 shrink-0 rounded-full"
          >
            <ArrowUp size={16} strokeWidth={1.8} aria-hidden />
          </Button>
        )}
      </div>
    </form>
  );
}
