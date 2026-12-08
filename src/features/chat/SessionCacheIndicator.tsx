// 标题栏会话级缓存命中率指示（T-055）：只读文本，挂拖拽区不阻断窗口拖动；无可统计步骤时不渲染。

import type { ChatMessage } from "@/types/ui-chat";

import { formatCacheHitRate, formatCacheHitTitle, sessionCacheStats } from "./cache-stats";

export function SessionCacheIndicator({ messages }: { messages: readonly Pick<ChatMessage, "steps">[] }) {
  const stats = sessionCacheStats(messages);
  if (!stats) return null;
  return (
    <span
      data-session-cache
      data-tauri-drag-region
      title={formatCacheHitTitle(stats, { scope: "session" })}
      className="mr-1.5 shrink-0 rounded-xs border border-hairline bg-surface-subtle px-2 py-0.5 text-meta text-fg-secondary tabular-nums"
    >
      {/* Tauri 拖拽属性只对 mousedown 直接目标生效，子元素须同样挂载才不阻断拖动 */}
      缓存命中{" "}
      <span data-tauri-drag-region className="font-medium text-fg">
        {formatCacheHitRate(stats)}
      </span>
    </span>
  );
}
