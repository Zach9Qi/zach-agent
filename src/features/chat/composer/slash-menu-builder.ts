// 对话输入舱 `/` 三分组菜单数据构建纯函数（「系统命令」「快捷模板」「技能」）（T-160）。

import { matchesQuery } from "@/lib/search-query";
import type { SkillSummaryDto, TemplateSummaryDto } from "@/types/ipc-prompts";

import {
  filterSlashCommands,
  slashCommandOptionId,
  type SlashCommandAssets,
  type SlashCommandContext,
  type SlashCommandId,
} from "./slash-command-registry";
import { filterSafeTemplates } from "@/shared/prompt-template";

export type SlashMenuGroupKey = "system" | "template" | "skill";

export type SlashMenuItem =
  | {
      readonly kind: "system";
      readonly key: string;
      readonly optionIdSuffix: string;
      readonly group: "system";
      readonly command: string;
      readonly label: string;
      readonly description: string;
      readonly scopeLabel?: string;
      readonly title: string;
      readonly disabled: boolean;
      readonly disabledReason?: string;
      readonly commandId: SlashCommandId;
    }
  | {
      readonly kind: "template";
      readonly key: string;
      readonly optionIdSuffix: string;
      readonly group: "template";
      readonly command: string;
      readonly label: string;
      readonly description: string;
      readonly scopeLabel?: string;
      readonly title: string;
      readonly disabled: false;
      readonly template: TemplateSummaryDto;
    }
  | {
      readonly kind: "skill";
      readonly key: string;
      readonly optionIdSuffix: string;
      readonly group: "skill";
      readonly command: string;
      readonly label: string;
      readonly description: string;
      readonly scopeLabel?: string;
      readonly title: string;
      readonly disabled: false;
      readonly skill: SkillSummaryDto;
    };

export interface SlashMenuGroup {
  readonly key: SlashMenuGroupKey;
  readonly label: string;
  readonly items: readonly SlashMenuItem[];
}

export interface SlashCommandMenuData {
  readonly groups: readonly SlashMenuGroup[];
  readonly items: readonly SlashMenuItem[];
}

export function slashMenuOptionId(menuId: string, item: SlashMenuItem): string {
  return item.kind === "system"
    ? slashCommandOptionId(menuId, item.commandId)
    : `${menuId}-option-${item.optionIdSuffix}`;
}

/**
 * 构建三分组斜杠菜单（「系统命令」「快捷模板」「技能」）：
 * 无匹配项的分组自动隐藏，零空组占位；保留命令名 `compact` 优先不与同名模板冲突。
 */
export function buildSlashCommandMenu(
  query: string,
  ctx: SlashCommandContext,
  assets?: SlashCommandAssets,
): SlashCommandMenuData {
  const systemItems: SlashMenuItem[] = filterSlashCommands(query, ctx).map((item) => {
    const disabledReason = item.disabled ? item.availability.disabledReason : undefined;
    return {
      kind: "system",
      key: `system:${item.definition.id}`,
      optionIdSuffix: item.definition.id,
      group: "system",
      command: item.definition.command,
      label: item.definition.command,
      description: item.definition.description,
      title: disabledReason
        ? `${item.definition.command} · ${item.definition.description}（${disabledReason}）`
        : `${item.definition.command} · ${item.definition.description}`,
      disabled: item.disabled,
      ...(disabledReason ? { disabledReason } : {}),
      commandId: item.definition.id,
    };
  });

  const templateItems: SlashMenuItem[] = filterSafeTemplates(assets?.templates ?? [])
    .filter((tpl) => matchesQuery(query, tpl.id, `/${tpl.id}`, tpl.title, tpl.description))
    .map((tpl) => {
      const summary = tpl.description ? `${tpl.title} · ${tpl.description}` : tpl.title;
      return {
        kind: "template",
        key: `template:${tpl.id}`,
        optionIdSuffix: `template-${tpl.id}`,
        group: "template",
        command: `/${tpl.id}`,
        label: tpl.title,
        description: summary !== tpl.id ? summary : "",
        ...(tpl.scope === "workspace" ? { scopeLabel: "工作区" } : {}),
        title: `/${tpl.id} · ${summary}`,
        disabled: false,
        template: tpl,
      };
    });

  const skillItems: SlashMenuItem[] = (assets?.skills ?? [])
    .filter((skill) => skill.missingTools.length === 0)
    .filter((skill) =>
      matchesQuery(
        query,
        skill.id,
        skill.name,
        `skill:${skill.id}`,
        `/skill:${skill.id}`,
        `skill:${skill.name}`,
        `/skill:${skill.name}`,
        skill.displayName,
        skill.description,
        ...skill.domains,
      ),
    )
    .map((skill) => {
      const namePart = skill.displayName !== skill.id ? skill.displayName : "";
      const summary = [namePart, skill.description].filter(Boolean).join(" · ");
      const scopeLabel =
        skill.invocation === "manual_only"
          ? "仅手动"
          : skill.scope === "workspace"
            ? "工作区"
            : undefined;
      return {
        kind: "skill",
        key: `skill:${skill.id}`,
        optionIdSuffix: `skill-${skill.id}`,
        group: "skill",
        command: `/skill:${skill.id}`,
        label: skill.displayName,
        description: summary,
        ...(scopeLabel ? { scopeLabel } : {}),
        title: summary ? `/skill:${skill.id} · ${summary}` : `/skill:${skill.id}`,
        disabled: false,
        skill,
      };
    });

  const groups: SlashMenuGroup[] = [];
  if (systemItems.length > 0) {
    groups.push({ key: "system", label: "系统命令", items: systemItems });
  }
  if (templateItems.length > 0) {
    groups.push({ key: "template", label: "快捷模板", items: templateItems });
  }
  if (skillItems.length > 0) {
    groups.push({ key: "skill", label: "技能", items: skillItems });
  }

  return {
    groups,
    items: [...systemItems, ...templateItems, ...skillItems],
  };
}
