import Check from "~icons/lucide/check";
import Copy from "~icons/lucide/copy";
import RotateCcw from "~icons/lucide/rotate-ccw";

import { Button } from "@/lib/ui/button";
import { useCopyFeedback } from "@/lib/ui/use-copy-feedback";
import type { ChatMessage } from "@/types/ui-chat";

import { formatMessageIsoDateTime, formatMessageTimestamp } from "../metrics/message-time";

export interface UserMessageFooterProps {
  message: ChatMessage;
  rewindDisabledReason: string | null;
  rewindBusy?: boolean;
  onRewind: (message: ChatMessage) => void;
}

/**
 * 用户气泡下方右对齐辅助操作与发送时间行（ADR-0023 第 5 节）：
 * 左侧固定占位的「复制」与「回退」图标按钮默认透明且禁指针事件，悬停或键盘聚焦所在消息时显出，
 * 确保右侧常显的发送时间绝不水平跳动。
 */
export function UserMessageFooter({
  message,
  rewindDisabledReason,
  rewindBusy = false,
  onRewind,
}: UserMessageFooterProps) {
  const { copied, copy } = useCopyFeedback();

  const formattedTime = formatMessageTimestamp(message.createdAtMs);
  const isoDateTime = formatMessageIsoDateTime(message.createdAtMs);
  const rewindDisabled = rewindDisabledReason !== null;

  return (
    <div className="mt-1 flex min-h-6 items-center justify-end gap-1.5">
      <div className="pointer-events-none flex items-center gap-0.5 opacity-0 transition-opacity duration-140 ease-apple group-focus-within:pointer-events-auto group-focus-within:opacity-100 group-hover:pointer-events-auto group-hover:opacity-100">
        <Button
          variant="plain"
          size="icon-sm"
          aria-label={copied ? "已复制消息" : "复制消息"}
          title={copied ? "已复制" : "复制"}
          onClick={() => void copy(message.content)}
        >
          {copied ? (
            <Check size={14} strokeWidth={1.6} aria-hidden />
          ) : (
            <Copy size={14} strokeWidth={1.6} aria-hidden />
          )}
        </Button>
        <Button
          variant="plain"
          size="icon-sm"
          aria-label="回退到此消息"
          aria-busy={rewindBusy || undefined}
          title={rewindDisabledReason ?? (rewindBusy ? "正在准备回退" : "回退到此消息")}
          disabled={rewindDisabled}
          onClick={() => {
            if (rewindBusy) return;
            onRewind(message);
          }}
        >
          <RotateCcw size={14} strokeWidth={1.6} aria-hidden />
        </Button>
      </div>
      {formattedTime !== null && (
        <time
          dateTime={isoDateTime}
          className="select-none text-meta text-fg-secondary tabular-nums"
        >
          {formattedTime}
        </time>
      )}
    </div>
  );
}
