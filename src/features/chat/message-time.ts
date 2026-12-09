import type { ChatMessage, ChatMessageStatus } from "@/types/ui-chat";

const OPTIMISTIC_MESSAGE_ID_RE = /^msg-\d+$/;

function pad2(value: number): string {
  return String(value).padStart(2, "0");
}

/**
 * 将 Unix 毫秒时间戳按本地时区 24 小时制格式化为 `yyyy-MM-dd HH:mm:ss`（ADR-0023 第 5 节）。
 * 缺失或非法数值返回 `null`，绝不在前端捏造时间。
 */
export function formatMessageTimestamp(ms: number | undefined): string | null {
  if (ms === undefined || !Number.isFinite(ms)) return null;
  const date = new Date(ms);
  if (Number.isNaN(date.getTime())) return null;
  const year = String(date.getFullYear()).padStart(4, "0");
  const month = pad2(date.getMonth() + 1);
  const day = pad2(date.getDate());
  const hours = pad2(date.getHours());
  const minutes = pad2(date.getMinutes());
  const seconds = pad2(date.getSeconds());
  return `${year}-${month}-${day} ${hours}:${minutes}:${seconds}`;
}

/** 生成 `<time dateTime>` 所需的标准 ISO-8601 字符串。 */
export function formatMessageIsoDateTime(ms: number | undefined): string | undefined {
  if (ms === undefined || !Number.isFinite(ms)) return undefined;
  const date = new Date(ms);
  if (Number.isNaN(date.getTime())) return undefined;
  return date.toISOString();
}

/** 判断助手消息是否已进入终态（`streaming` 与缺省状态不展示最终时间）。 */
export function isTerminalAssistantStatus(status: ChatMessageStatus | undefined): boolean {
  return (
    status === "completed" ||
    status === "cancelled" ||
    status === "max_steps_exceeded" ||
    status === "failed"
  );
}

/** 判断用户消息是否已完成后端落盘锚定（持有权威 ID 且具备有效毫秒时间戳）。 */
export function isCommittedUserMessage(
  message: Pick<ChatMessage, "id" | "role" | "createdAtMs">,
): boolean {
  return (
    message.role === "user" &&
    message.id.trim().length > 0 &&
    !OPTIMISTIC_MESSAGE_ID_RE.test(message.id) &&
    message.createdAtMs !== undefined &&
    Number.isFinite(message.createdAtMs)
  );
}

export interface RewindAvailabilityInput {
  isDesktop: boolean;
  isStreaming: boolean;
  sessionLoading?: boolean;
  rewindBusy?: boolean;
}

/** 返回不可回退时的简短提示；返回 `null` 表示允许发起回退。 */
export function getRewindDisabledReason(
  message: Pick<ChatMessage, "id" | "role" | "createdAtMs">,
  options: RewindAvailabilityInput,
): string | null {
  if (!options.isDesktop) return "桌面应用中可回退";
  if (options.isStreaming) return "生成中无法回退";
  if (options.sessionLoading) return "会话加载中";
  if (options.rewindBusy) return "正在准备回退";
  if (!isCommittedUserMessage(message)) return "消息尚未落盘";
  return null;
}
