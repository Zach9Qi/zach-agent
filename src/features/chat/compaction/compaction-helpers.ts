// 对话侧上下文状态计算、`/compact` 命令解析与压缩分界线时间轴交错纯函数（T-085 / ADR-0025）。
// 零 React / DOM 依赖，归属底层纯单测层（testing-strategy.md）。

import type {
  CompactionTriggerKind,
  ContextStatusDto,
  ContextUsageSource,
  SessionCompactionDto,
} from "@/types/ipc-chat";
import type { ChatMessage } from "@/types/ui-chat";

/** 与后端 `compact_ops::MAX_COMPACT_FOCUS_CHARS` 对齐的最大保留重点字符数。 */
export const MAX_COMPACT_FOCUS_CHARS = 1_000;

export type CompactSlashParseResult =
  | { readonly isCompact: true; readonly focus?: string }
  | { readonly isCompact: false };

const COMPACT_SLASH_RE = /^\/compact(?:\s+([\s\S]*))?$/;

/**
 * 识别输入舱中的 `/compact [保留重点]` 快捷命令：
 * 仅严格匹配 `/compact` 或 `/compact <空白><正文>`，不误拦 `/compacts` 等其他前缀；
 * 多行保留重点的换行会被折叠为空格，避免触碰后端控制字符校验。
 */
export function parseCompactSlashCommand(rawDraft: string): CompactSlashParseResult {
  const trimmed = rawDraft.trim();
  const match = COMPACT_SLASH_RE.exec(trimmed);
  if (!match) {
    return { isCompact: false };
  }
  const rawFocus = match[1];
  if (rawFocus === undefined) {
    return { isCompact: true };
  }
  const normalized = normalizeCompactFocusWhitespace(rawFocus);
  return normalized.length > 0 ? { isCompact: true, focus: normalized } : { isCompact: true };
}

function normalizeCompactFocusWhitespace(raw: string): string {
  return raw.replace(/[\r\n\t]+/g, " ").trim();
}

function hasDisallowedControlChar(text: string): boolean {
  for (const ch of text) {
    const code = ch.codePointAt(0) ?? 0;
    if (code <= 0x1f || (code >= 0x7f && code <= 0x9f)) {
      return true;
    }
  }
  return false;
}

export type FocusValidationResult =
  | { readonly ok: true; readonly value?: string }
  | { readonly ok: false; readonly message: string };

/** 校验并归一化手动压缩的可选 `focus` 参数（与后端 `validate_compact_focus` 口径一致）。 */
export function validateCompactFocus(rawFocus: string | undefined): FocusValidationResult {
  if (rawFocus === undefined) {
    return { ok: true };
  }
  const normalized = normalizeCompactFocusWhitespace(rawFocus);
  if (normalized.length === 0) {
    return { ok: true };
  }
  if (hasDisallowedControlChar(normalized)) {
    return { ok: false, message: "保留重点不能包含控制字符" };
  }
  if (Array.from(normalized).length > MAX_COMPACT_FOCUS_CHARS) {
    return { ok: false, message: `保留重点不能超过 ${MAX_COMPACT_FOCUS_CHARS} 个字符` };
  }
  return { ok: true, value: normalized };
}

export type ContextPressureLevel = "normal" | "warning" | "critical";

/** 计算上下文窗口占用百分比（四舍五入整数，真实反映超窗超过 100% 的情形）。 */
export function computeContextUsagePercent(status: ContextStatusDto): number {
  if (status.windowTokens <= 0 || status.usedTokens <= 0) return 0;
  return Math.round((status.usedTokens / status.windowTokens) * 100);
}

/** 格式化指标带上下文占用百分比：非零不足 1% 显示 `<1%`，其余显示整数百分比。 */
export function formatContextUsagePercent(status: ContextStatusDto): string {
  if (status.windowTokens <= 0 || status.usedTokens <= 0) return "0%";
  const rounded = computeContextUsagePercent(status);
  if (rounded === 0) return "<1%";
  return `${rounded}%`;
}

/** 推导上下文水位信号级别：硬裁剪或 >= 95% 为 critical；达自动压缩阈值或建议压缩为 warning；其余 normal。 */
export function resolveContextPressureLevel(status: ContextStatusDto): ContextPressureLevel {
  const ratio = status.windowTokens > 0 ? status.usedTokens / status.windowTokens : 0;
  if (status.appliedHardTruncate || ratio >= 0.95) {
    return "critical";
  }
  if (
    status.compactionRecommended ||
    (status.autoCompactThresholdTokens > 0 && status.usedTokens >= status.autoCompactThresholdTokens)
  ) {
    return "warning";
  }
  return "normal";
}

export interface ContextBreakdownBar {
  readonly systemPercent: number;
  readonly toolsPercent: number;
  readonly messagesPercent: number;
  readonly thresholdPercent: number | null;
}

/** 计算三段分项进度条与自动压缩阈值刻度位置（均钳位在 `0..=100` 以内且三段之和不超过 100）。 */
export function computeContextBreakdownBar(status: ContextStatusDto): ContextBreakdownBar {
  if (status.windowTokens <= 0) {
    return { systemPercent: 0, toolsPercent: 0, messagesPercent: 0, thresholdPercent: null };
  }
  const toPct = (tokens: number) => Math.max(0, (Math.max(0, tokens) / status.windowTokens) * 100);
  const rawSystem = toPct(status.systemTokens);
  const rawTools = toPct(status.toolsTokens);
  const rawMessages = toPct(status.messagesTokens);
  const total = rawSystem + rawTools + rawMessages;
  const scale = total > 100 ? 100 / total : 1;

  const thresholdPercent =
    status.autoCompactThresholdTokens > 0
      ? Math.min(100, Math.max(0, Math.round(toPct(status.autoCompactThresholdTokens))))
      : null;

  return {
    systemPercent: Number((rawSystem * scale).toFixed(2)),
    toolsPercent: Number((rawTools * scale).toFixed(2)),
    messagesPercent: Number((rawMessages * scale).toFixed(2)),
    thresholdPercent,
  };
}

export function formatCompactionTriggerLabel(triggerKind: CompactionTriggerKind): string {
  switch (triggerKind) {
    case "auto":
      return "自动";
    case "manual":
      return "手动";
    case "overflow_recovery":
      return "超窗应急";
  }
}

export function formatContextUsageSourceLabel(source: ContextUsageSource): string {
  switch (source) {
    case "exact":
    case "exact_plus_delta":
      return "精确";
    case "estimated":
      return "估算";
  }
}

export function formatStreamCompactingPhase(triggerKind: CompactionTriggerKind): string {
  if (triggerKind === "overflow_recovery") {
    return "上下文超窗，正在应急压缩…";
  }
  return "正在压缩上下文…";
}

function compareCompactions(a: SessionCompactionDto, b: SessionCompactionDto): number {
  if (a.createdAtMs !== b.createdAtMs) return a.createdAtMs - b.createdAtMs;
  if (a.firstKeptSeq !== b.firstKeptSeq) return a.firstKeptSeq - b.firstKeptSeq;
  return a.id.localeCompare(b.id);
}

/** 按 `id` 去重追加或更新压缩检查点，并维持时间升序排列。 */
export function upsertCompactionRecord(
  existing: readonly SessionCompactionDto[],
  incoming: SessionCompactionDto,
): SessionCompactionDto[] {
  const index = existing.findIndex((item) => item.id === incoming.id);
  const next =
    index >= 0
      ? existing.map((item, i) => (i === index ? incoming : item))
      : [...existing, incoming];
  return next.sort(compareCompactions);
}

export type ChatTimelineItem =
  | { readonly kind: "message"; readonly message: ChatMessage; readonly messageIndex: number }
  | { readonly kind: "compaction"; readonly compaction: SessionCompactionDto };

/**
 * 将对话消息与非破坏性压缩检查点按压缩实际发生时间（`createdAtMs`）交错排列：
 * - 流式尚未落盘的助手消息或乐观用户消息（`createdAtMs === undefined`）视作 `+Infinity`，
 *   确保流中自动压缩插在已落盘用户消息与流式助手回复之间，与 SQLite 历史重载严格同构；
 * - 手动 `/compact` 的 `createdAtMs` 晚于末条消息，直接落在对话末尾。
 */
export function interleaveMessagesAndCompactions(
  messages: readonly ChatMessage[],
  compactions: readonly SessionCompactionDto[],
): ChatTimelineItem[] {
  if (compactions.length === 0) {
    return messages.map((message, messageIndex) => ({
      kind: "message",
      message,
      messageIndex,
    }));
  }

  const orderedCompactions = [...compactions].sort(compareCompactions);
  const items: ChatTimelineItem[] = [];
  let cIdx = 0;

  for (let messageIndex = 0; messageIndex < messages.length; messageIndex += 1) {
    const message = messages[messageIndex];
    if (!message) continue;
    const messageTime =
      message.createdAtMs !== undefined && Number.isFinite(message.createdAtMs)
        ? message.createdAtMs
        : Number.POSITIVE_INFINITY;
    while (cIdx < orderedCompactions.length) {
      const candidate = orderedCompactions[cIdx];
      if (!candidate || candidate.createdAtMs >= messageTime) break;
      items.push({ kind: "compaction", compaction: candidate });
      cIdx += 1;
    }
    items.push({ kind: "message", message, messageIndex });
  }

  while (cIdx < orderedCompactions.length) {
    const candidate = orderedCompactions[cIdx];
    if (candidate) {
      items.push({ kind: "compaction", compaction: candidate });
    }
    cIdx += 1;
  }

  return items;
}
