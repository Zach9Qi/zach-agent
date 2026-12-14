// 对话输入舱斜杠命令注册表、结构化草稿与解析纯函数（T-121）。
// 零 React / DOM 依赖，归属底层纯单测层（docs/quality/testing-strategy.md）。

import { matchesQuery } from "@/lib/search-query";
import { findEdgeEnabledIndex, findNextEnabledIndex } from "@/lib/ui/option-navigation";
import type { PendingImageAttachment } from "@/types/ui-chat";

import {
  areComposerSegmentsEqual,
  hasImageRefSegments,
  normalizeComposerSegments,
  removeAttachmentRefsFromSegments,
  serializeComposerSegments,
  type ComposerSegment,
} from "./composer-segments";

export type { ComposerSegment };

export type SlashCommandId = "compact";

export interface ComposerDraft {
  readonly commandId: SlashCommandId | null;
  readonly text: string;
  readonly segments?: readonly ComposerSegment[];
  readonly attachments?: readonly PendingImageAttachment[];
}

export const EMPTY_COMPOSER_DRAFT: ComposerDraft = {
  commandId: null,
  text: "",
};

export function plainDraft(text: string): ComposerDraft {
  return text === "" ? EMPTY_COMPOSER_DRAFT : { commandId: null, text };
}

export function areComposerDraftsEqual(a: ComposerDraft, b: ComposerDraft): boolean {
  if (a.commandId !== b.commandId || a.text !== b.text) return false;
  if (!areComposerSegmentsEqual(a.segments, b.segments)) return false;
  const aAtt = a.attachments ?? [];
  const bAtt = b.attachments ?? [];
  return aAtt.length === bAtt.length && aAtt.every((item, i) => item.id === bAtt[i]?.id);
}

export interface SlashCommandContext {
  readonly isDesktop: boolean;
  readonly hasMessages: boolean;
  readonly isStreaming: boolean;
  readonly isManualCompacting: boolean;
  readonly sessionLoading: boolean;
  readonly workspaceSaving: boolean;
  readonly approvalModeSaving: boolean;
  readonly rewindBusy: boolean;
}

export interface SlashCommandAvailability {
  readonly enabled: boolean;
  readonly disabledReason?: string;
}

export interface SlashCommandDefinition {
  readonly id: SlashCommandId;
  readonly name: string;
  readonly command: `/${string}`;
  readonly description: string;
  readonly keywords?: readonly string[];
  readonly composerPlaceholder: string;
  readonly submitLabel: string;
  readonly evaluateAvailability: (ctx: SlashCommandContext) => SlashCommandAvailability;
}

export interface EvaluatedSlashCommand {
  readonly definition: SlashCommandDefinition;
  readonly availability: SlashCommandAvailability;
  /** 与 `src/lib/ui/option-navigation.ts` 的 `NavigableOption` 对齐。 */
  readonly disabled: boolean;
}

function evaluateCompactAvailability(ctx: SlashCommandContext): SlashCommandAvailability {
  if (!ctx.isDesktop) {
    return { enabled: false, disabledReason: "仅桌面可用" };
  }
  if (ctx.isManualCompacting) {
    return { enabled: false, disabledReason: "正在压缩" };
  }
  if (ctx.isStreaming) {
    return { enabled: false, disabledReason: "正在生成" };
  }
  if (ctx.sessionLoading) {
    return { enabled: false, disabledReason: "正在加载" };
  }
  if (ctx.workspaceSaving) {
    return { enabled: false, disabledReason: "正在保存工作区" };
  }
  if (ctx.approvalModeSaving) {
    return { enabled: false, disabledReason: "正在切换权限" };
  }
  if (ctx.rewindBusy) {
    return { enabled: false, disabledReason: "正在回退" };
  }
  if (!ctx.hasMessages) {
    return { enabled: false, disabledReason: "暂无历史消息" };
  }
  return { enabled: true };
}

export const SLASH_COMMANDS: readonly SlashCommandDefinition[] = [
  {
    id: "compact",
    name: "compact",
    command: "/compact",
    description: "压缩对话历史",
    keywords: ["摘要", "上下文"],
    composerPlaceholder: "保留重点（可选），Enter 执行",
    submitLabel: "执行 /compact",
    evaluateAvailability: evaluateCompactAvailability,
  },
];

const SLASH_COMMAND_BY_ID: Readonly<Record<SlashCommandId, SlashCommandDefinition>> = {
  compact: SLASH_COMMANDS[0] as SlashCommandDefinition,
};

const SLASH_QUERY_RE = /^\/([^\s/]*)$/;
const NON_EMPTY_SINGLE_SLASH_RE = /^\/([^\s/]+)$/;
const SLASH_COMMAND_WITH_WHITESPACE_RE = /^\/([^\s/]+)[\t \r\n]+([\s\S]*)$/;
const PLAIN_SLASH_COMMAND_RE = /^\/([^\s/]+)(?:[\t \r\n]+([\s\S]*))?$/;

export function getSlashCommand(id: SlashCommandId): SlashCommandDefinition {
  return SLASH_COMMAND_BY_ID[id];
}

export function slashCommandOptionId(menuId: string, commandId: SlashCommandId): string {
  return `${menuId}-option-${commandId}`;
}

function matchesCommandQuery(query: string, definition: SlashCommandDefinition): boolean {
  return matchesQuery(
    query,
    definition.name,
    definition.command,
    definition.description,
    ...(definition.keywords ?? []),
  );
}

function findCommandByToken(rawToken: string): SlashCommandDefinition | null {
  const token = rawToken.toLowerCase();
  return SLASH_COMMANDS.find((item) => item.name === token) ?? null;
}

/** 按命令名与中文用途双向模糊过滤，并结合当前会话态计算可用性与原因。 */
export function filterSlashCommands(
  query: string,
  ctx: SlashCommandContext,
): EvaluatedSlashCommand[] {
  return SLASH_COMMANDS.filter((definition) => matchesCommandQuery(query, definition)).map(
    (definition) => {
      const availability = definition.evaluateAvailability(ctx);
      return {
        definition,
        availability,
        disabled: !availability.enabled,
      };
    },
  );
}

/**
 * 仅普通态且文本满足单段 `/[^\s/]*` 时返回斜杠查询串（不含前导 `/`）；
 * 命令态或含多个 `/` 的路径（如 `/usr/local/bin`）返回 `null`，自动退出菜单。
 */
export function extractSlashQuery(draft: ComposerDraft): string | null {
  if (draft.commandId !== null || hasImageRefSegments(draft.segments)) return null;
  const match = SLASH_QUERY_RE.exec(draft.text);
  return match ? (match[1] ?? "") : null;
}

/**
 * 响应文本框变更：
 * - 命令态下仅更新参数文本，不再重复解析斜杠命令；
 * - 普通态下识别已知命令后跟空白（键入 `/compact `、`/COMPACT ` 或整段粘贴 `/compact 保留接口`），
 *   自动拆入结构化命令态 `{ commandId, text }`；未知词或多段路径保持普通文本。
 */
export function applyComposerTextChange(
  currentDraft: ComposerDraft,
  nextText: string,
): ComposerDraft {
  const carry = currentDraft.attachments?.length ? { attachments: currentDraft.attachments } : {};
  if (currentDraft.commandId !== null) {
    return { commandId: currentDraft.commandId, text: nextText, ...carry };
  }
  const match = SLASH_COMMAND_WITH_WHITESPACE_RE.exec(nextText);
  if (match) {
    const matched = findCommandByToken(match[1] ?? "");
    if (matched) {
      return { commandId: matched.id, text: match[2] ?? "", ...carry };
    }
  }
  return currentDraft.attachments?.length
    ? { commandId: null, text: nextText, attachments: currentDraft.attachments }
    : plainDraft(nextText);
}

/**
 * 响应包含行内图片引用胶囊的分段草稿变更：
 * - 无图片胶囊时自动退化为普通文本草稿（不挂载 `segments`），并复用斜杠命令自动拆分规则；
 * - 含图片胶囊时始终保持 `text` 与 `segments` 按当前待发附件顺序实时同步。
 */
export function applyComposerSegmentsChange(
  currentDraft: ComposerDraft,
  rawSegments: readonly ComposerSegment[],
  nextAttachments?: readonly PendingImageAttachment[],
): ComposerDraft {
  const attachments = nextAttachments ?? currentDraft.attachments;
  const normalized = normalizeComposerSegments(rawSegments);
  const text = serializeComposerSegments(normalized, attachments);
  const hasAttachments = Boolean(attachments && attachments.length > 0);

  if (!hasImageRefSegments(normalized)) {
    const baseDraft: ComposerDraft = {
      commandId: currentDraft.commandId,
      text: currentDraft.text,
      ...(hasAttachments && attachments ? { attachments } : {}),
    };
    return applyComposerTextChange(baseDraft, text);
  }

  return {
    commandId: currentDraft.commandId,
    text,
    segments: normalized,
    ...(hasAttachments && attachments ? { attachments } : {}),
  };
}

/**
 * 从待发附件条移除单张图片时同步更新草稿：
 * 清理指向被删图片的胶囊，并将剩余胶囊与 `draft.text` 按新顺序自动重编号。
 */
export function removePendingAttachmentFromDraft(
  currentDraft: ComposerDraft,
  attachmentId: string,
): ComposerDraft {
  const nextAttachments = (currentDraft.attachments ?? []).filter((item) => item.id !== attachmentId);
  const carry = nextAttachments.length > 0 ? { attachments: nextAttachments } : {};
  if (!hasImageRefSegments(currentDraft.segments)) {
    return {
      commandId: currentDraft.commandId,
      text: currentDraft.text,
      ...carry,
    };
  }
  const nextSegments = removeAttachmentRefsFromSegments(
    currentDraft.segments ?? [],
    nextAttachments,
  );
  const nextHasRefs = hasImageRefSegments(nextSegments);
  const nextText = serializeComposerSegments(nextSegments, nextAttachments);
  return {
    commandId: currentDraft.commandId,
    text: nextText,
    ...(nextHasRefs ? { segments: nextSegments } : {}),
    ...carry,
  };
}

/** 识别不含参数的精确单段已知命令（大小写不敏感，如 `/compact`、`/COMPACT`）。 */
export function findExactSlashCommand(rawText: string): SlashCommandDefinition | null {
  const match = NON_EMPTY_SINGLE_SLASH_RE.exec(rawText.trim());
  if (!match) return null;
  return findCommandByToken(match[1] ?? "");
}

function parsePlainSlashCommand(
  rawText: string,
): { readonly commandId: SlashCommandId; readonly text: string } | null {
  const match = PLAIN_SLASH_COMMAND_RE.exec(rawText.trim());
  if (!match) return null;
  const matched = findCommandByToken(match[1] ?? "");
  if (!matched) return null;
  return {
    commandId: matched.id,
    text: match[2] ?? "",
  };
}

/**
 * 单段未完整/未知斜杠输入（满足 `/[^\s/]*` 且非已注册精确命令，如 `/`、`/co`、`/comp`、`/摘要`、`/compcat`）
 * 返回 true，阻断回车与发送按钮提交，防误将未确认的斜杠文本发送给模型。
 */
export function isUnknownSingleSegmentSlash(draft: ComposerDraft): boolean {
  if (draft.commandId !== null || hasImageRefSegments(draft.segments)) return false;
  const trimmed = draft.text.trim();
  if (!SLASH_QUERY_RE.test(trimmed)) return false;
  return findExactSlashCommand(trimmed) === null;
}

/**
 * 处理斜杠菜单方向键导航（ArrowDown / ArrowUp / Home / End），复用 `option-navigation.ts`。
 * 返回 `{ handled: false }` 表示非导航键；`targetIndex === -1` 表示无可用候选项。
 */
export function resolveSlashMenuNavigation(
  key: string,
  items: readonly EvaluatedSlashCommand[],
  highlightedIndex: number,
): { readonly handled: false } | { readonly handled: true; readonly targetIndex: number } {
  switch (key) {
    case "ArrowDown":
      return {
        handled: true,
        targetIndex: findNextEnabledIndex(items, highlightedIndex < 0 ? -1 : highlightedIndex, 1),
      };
    case "ArrowUp":
      return {
        handled: true,
        targetIndex: findNextEnabledIndex(items, highlightedIndex < 0 ? 0 : highlightedIndex, -1),
      };
    case "Home":
      return { handled: true, targetIndex: findEdgeEnabledIndex(items, true) };
    case "End":
      return { handled: true, targetIndex: findEdgeEnabledIndex(items, false) };
    default:
      return { handled: false };
  }
}

export type ComposerSubmission =
  | { readonly kind: "command"; readonly commandId: SlashCommandId; readonly argsText: string }
  | { readonly kind: "message"; readonly content: string }
  | { readonly kind: "blocked"; readonly reason: "empty" | "unknown_command" };

/**
 * 统一分派提交意图：
 * 1. 命令态优先按 `draft.commandId` 执行，允许空参数；
 * 2. 普通态兜底兼容整段粘贴已知命令（如 `/compact` 或 `/COMPACT 保留重点`）；
 * 3. 单段未知 `/xxx` 阻断发送，多段路径（如 `/usr/local/bin`）与普通文本正常放行。
 */
export function resolveComposerSubmission(draft: ComposerDraft): ComposerSubmission {
  if (draft.commandId !== null) {
    return {
      kind: "command",
      commandId: draft.commandId,
      argsText: draft.text,
    };
  }
  const trimmed = draft.text.trim();
  if (trimmed === "") {
    if ((draft.attachments?.length ?? 0) > 0) {
      return { kind: "message", content: "" };
    }
    return { kind: "blocked", reason: "empty" };
  }
  const plainCommand = parsePlainSlashCommand(trimmed);
  if (plainCommand !== null) {
    return {
      kind: "command",
      commandId: plainCommand.commandId,
      argsText: plainCommand.text,
    };
  }
  if (isUnknownSingleSegmentSlash(draft)) {
    return { kind: "blocked", reason: "unknown_command" };
  }
  return { kind: "message", content: trimmed };
}
