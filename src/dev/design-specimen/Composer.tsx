import { ArrowUp, ChevronDown, Paperclip, Square } from "lucide-react";
import { useRef, useState } from "react";

import { Button } from "@/lib/ui/button";
import { useAutoResizeTextarea } from "@/lib/ui/use-auto-resize-textarea";

// 底部悬浮输入舱（patterns.md 第 6 节）。文本框无边框，focus-within 的实色 1px 环是唯一焦点指示。
export function Composer() {
  const [text, setText] = useState("");
  const [generating, setGenerating] = useState(false);
  const textareaRef = useRef<HTMLTextAreaElement>(null);
  useAutoResizeTextarea(textareaRef, text);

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
        placeholder="描述任务，或用 @ 引用文件"
        className="block max-h-[min(140px,22vh)] min-h-11 w-full resize-none overflow-y-auto bg-transparent text-body text-fg outline-none placeholder:text-fg-tertiary"
      />
      <div className="mt-2 flex items-center gap-1.5 border-t border-hairline pt-2">
        <Button className="h-7 gap-1.5 rounded-sm border border-hairline bg-surface-subtle px-2 text-fg hover:border-border-strong hover:bg-fill-hover">
          默认模型
          <ChevronDown size={14} strokeWidth={1.6} aria-hidden className="text-fg-secondary" />
        </Button>
        <Button
          aria-label="挂载工作区文件"
          className="size-7 rounded-sm border border-hairline bg-surface-subtle hover:border-border-strong hover:bg-fill-hover"
        >
          <Paperclip size={15} strokeWidth={1.6} aria-hidden />
        </Button>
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
