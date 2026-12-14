// 对话输入舱内置系统斜杠命令注册表、可用性计算与键盘导航（T-121 / T-160）。

import { matchesQuery } from "@/lib/search-query";
import {
  findEdgeEnabledIndex,
  findNextEnabledIndex,
  type NavigableOption,
} from "@/lib/ui/option-navigation";
import type { SkillSummaryDto, TemplateSummaryDto } from "@/types/ipc-prompts";

export type SlashCommandId = "compact";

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

export interface SlashCommandAssets {
  readonly templates?: readonly TemplateSummaryDto[];
  readonly skills?: readonly SkillSummaryDto[];
  readonly date?: string | null;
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

const NON_EMPTY_SINGLE_SLASH_RE = /^\/([^\s/]+)$/;

export function getSlashCommand(id: SlashCommandId): SlashCommandDefinition {
  return SLASH_COMMAND_BY_ID[id];
}

export function slashCommandOptionId(menuId: string, commandId: SlashCommandId): string {
  return `${menuId}-option-${commandId}`;
}

export function findCommandByToken(rawToken: string): SlashCommandDefinition | null {
  const token = rawToken.toLowerCase();
  return SLASH_COMMANDS.find((item) => item.name === token) ?? null;
}

/** 识别不含参数的精确单段内置系统命令（大小写不敏感，如 `/compact`、`/COMPACT`）。 */
export function findExactSlashCommand(rawText: string): SlashCommandDefinition | null {
  const match = NON_EMPTY_SINGLE_SLASH_RE.exec(rawText.trim());
  if (!match) return null;
  return findCommandByToken(match[1] ?? "");
}

/** 按命令名与中文用途双向模糊过滤，并结合当前会话态计算可用性与原因。 */
export function filterSlashCommands(
  query: string,
  ctx: SlashCommandContext,
): EvaluatedSlashCommand[] {
  return SLASH_COMMANDS.filter((definition) =>
    matchesQuery(
      query,
      definition.name,
      definition.command,
      definition.description,
      ...(definition.keywords ?? []),
    ),
  ).map((definition) => {
    const availability = definition.evaluateAvailability(ctx);
    return {
      definition,
      availability,
      disabled: !availability.enabled,
    };
  });
}

/**
 * 处理斜杠菜单方向键导航（ArrowDown / ArrowUp / Home / End），复用 `option-navigation.ts`。
 * 返回 `{ handled: false }` 表示非导航键；`targetIndex === -1` 表示无可用候选项。
 */
export function resolveSlashMenuNavigation(
  key: string,
  items: readonly NavigableOption[],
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
