// 对话侧上下文状态计算、六模块估算分布整理、`/compact` 命令解析与压缩分界线时间轴交错纯函数（T-085 / T-120 / T-127 / ADR-0025）。
// 零 React / DOM 依赖，归属底层纯单测层（testing-strategy.md）。

import type {
  CompactionTriggerKind,
  ContextStatusDto,
  SessionCompactionDto,
} from "@/types/ipc-chat";
import type { ChatMessage } from "@/types/ui-chat";

/** 与后端 `compact_ops::MAX_COMPACT_FOCUS_CHARS` 对齐的最大保留重点字符数。 */
export const MAX_COMPACT_FOCUS_CHARS = 1_000;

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

/** 仅当上下文遥测来自模型真实回报的纯准确态且存在有效占用时才允许在指标带展示。 */
export function isDisplayableExactContextStatus(
  status: ContextStatusDto | null | undefined,
): status is ContextStatusDto {
  return status != null && status.usageSource === "exact" && status.usedTokens > 0;
}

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

/** 推导上下文水位信号级别：硬裁剪或已对齐窗口 >= 95% 为 critical；已对齐窗口达自动压缩阈值或建议压缩为 warning；其余 normal。 */
export function resolveContextPressureLevel(status: ContextStatusDto): ContextPressureLevel {
  if (status.appliedHardTruncate) {
    return "critical";
  }
  if (!status.windowTokensKnown || status.windowTokens <= 0) {
    return "normal";
  }
  const ratio = status.usedTokens / status.windowTokens;
  if (ratio >= 0.95) {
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

export interface ContextUsageBar {
  readonly usedPercent: number;
  readonly thresholdPercent: number | null;
}

/** 计算单段总占用进度条宽度与自动压缩阈值刻度位置（均钳位在 `0..=100` 以内；窗口未对齐时归零）。 */
export function computeContextUsageBar(status: ContextStatusDto): ContextUsageBar {
  if (!status.windowTokensKnown || status.windowTokens <= 0) {
    return { usedPercent: 0, thresholdPercent: null };
  }
  const toPct = (tokens: number) => Math.max(0, (Math.max(0, tokens) / status.windowTokens) * 100);
  const usedPercent = Math.min(100, Number(toPct(status.usedTokens).toFixed(2)));
  const thresholdPercent =
    status.autoCompactThresholdTokens > 0
      ? Math.min(100, Math.max(0, Math.round(toPct(status.autoCompactThresholdTokens))))
      : null;

  return {
    usedPercent,
    thresholdPercent,
  };
}

export type ContextBreakdownModuleKey =
  | "system"
  | "tools"
  | "summary"
  | "conversation"
  | "toolIo"
  | "media";

export interface ContextBreakdownItem {
  readonly key: ContextBreakdownModuleKey;
  readonly label: string;
  readonly tokens: number;
  /** 占当前总已用上下文的比例（`0..=100`，两位小数，供进度条宽度使用）。 */
  readonly sharePercent: number;
  /** 占比展示文案：单项非零为 `100%`，多项时不足 `0.5%` 显示 `<1%`、未达 `100%` 封顶 `99%`。 */
  readonly shareLabel: string;
}

interface RawBreakdownModule {
  readonly key: ContextBreakdownModuleKey;
  readonly label: string;
  readonly tokens: number;
}

/**
 * 将后端六模块等比归一化估算结果整理为只读浮层展示项：
 * - 按固定业务顺序输出，严格隐藏 `<= 0` 或非有限值模块；
 * - 占比分母取非零项总和（后端不变量下恒等于 `usedTokens`），不依赖兜底上下文窗口。
 */
export function buildContextBreakdownItems(status: ContextStatusDto): ContextBreakdownItem[] {
  const { breakdown } = status;
  const candidates: readonly RawBreakdownModule[] = [
    { key: "system", label: "系统指令", tokens: breakdown.systemTokens },
    { key: "tools", label: "工具定义", tokens: breakdown.toolsTokens },
    { key: "summary", label: "压缩摘要", tokens: breakdown.summaryTokens },
    { key: "conversation", label: "对话文本", tokens: breakdown.conversationTokens },
    { key: "toolIo", label: "工具调用与输出", tokens: breakdown.toolIoTokens },
    { key: "media", label: "图片附件", tokens: breakdown.mediaTokens },
  ];

  const nonZero: RawBreakdownModule[] = [];
  let totalTokens = 0;
  for (const candidate of candidates) {
    if (!Number.isFinite(candidate.tokens) || candidate.tokens <= 0) continue;
    const tokens = Math.round(candidate.tokens);
    if (tokens <= 0) continue;
    nonZero.push({ key: candidate.key, label: candidate.label, tokens });
    totalTokens += tokens;
  }

  if (nonZero.length === 0 || totalTokens <= 0) {
    return [];
  }

  return nonZero.map((item) => {
    if (nonZero.length === 1) {
      return {
        ...item,
        sharePercent: 100,
        shareLabel: "100%",
      };
    }
    const ratio = item.tokens / totalTokens;
    const sharePercent = Math.min(100, Math.max(0, Number((ratio * 100).toFixed(2))));
    const rounded = Math.round(ratio * 100);
    const shareLabel = rounded <= 0 ? "<1%" : rounded >= 100 ? "99%" : `${rounded}%`;
    return {
      ...item,
      sharePercent,
      shareLabel,
    };
  });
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
