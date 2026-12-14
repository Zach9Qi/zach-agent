// 对话输入舱结构化草稿状态、斜杠解析与提交分派纯函数（T-121 / T-160）。
// 零 React / DOM 依赖，归属底层纯单测层（docs/quality/testing-strategy.md）。

import type { SkillSummaryDto, TemplateArgSpecDto, TemplateSummaryDto } from "@/types/ipc-prompts";
import type { PendingImageAttachment } from "@/types/ui-chat";

import {
  areComposerSegmentsEqual,
  hasImageRefSegments,
  normalizeComposerSegments,
  removeAttachmentRefsFromSegments,
  serializeComposerSegments,
  type ComposerSegment,
} from "./composer-segments";
import {
  findCommandByToken,
  type SlashCommandAssets,
  type SlashCommandDefinition,
  type SlashCommandId,
} from "./slash-command-registry";
import {
  expandPromptTemplate,
  filterSafeTemplates,
  isReservedTemplateSlug,
} from "@/shared/prompt-template";

export interface ComposerTemplateRef {
  readonly id: string;
  readonly title: string;
  readonly description: string;
  readonly args: readonly TemplateArgSpecDto[];
  readonly body: string;
}

export interface ComposerDraft {
  readonly commandId: SlashCommandId | null;
  readonly text: string;
  readonly segments?: readonly ComposerSegment[];
  readonly attachments?: readonly PendingImageAttachment[];
  readonly template?: ComposerTemplateRef;
  readonly templateArgs?: Readonly<Record<string, string>>;
  readonly explicitSkills?: readonly string[];
}

export const EMPTY_COMPOSER_DRAFT: ComposerDraft = {
  commandId: null,
  text: "",
};

export function plainDraft(text: string): ComposerDraft {
  return text === "" ? EMPTY_COMPOSER_DRAFT : { commandId: null, text };
}

function areStringRecordsEqual(
  a: Readonly<Record<string, string>> | undefined,
  b: Readonly<Record<string, string>> | undefined,
): boolean {
  const keysA = a ? Object.keys(a) : [];
  const keysB = b ? Object.keys(b) : [];
  if (keysA.length !== keysB.length) return false;
  return keysA.every((key) => b !== undefined && Object.hasOwn(b, key) && a?.[key] === b[key]);
}

function areStringArraysEqual(
  a: readonly string[] | undefined,
  b: readonly string[] | undefined,
): boolean {
  const listA = a ?? [];
  const listB = b ?? [];
  return listA.length === listB.length && listA.every((item, idx) => item === listB[idx]);
}

function areTemplateRefsEqual(
  a: ComposerTemplateRef | undefined,
  b: ComposerTemplateRef | undefined,
): boolean {
  if (a === b) return true;
  if (!a || !b) return false;
  return (
    a.id === b.id &&
    a.title === b.title &&
    a.description === b.description &&
    a.body === b.body &&
    a.args.length === b.args.length &&
    a.args.every(
      (arg, idx) =>
        arg.name === b.args[idx]?.name &&
        arg.required === b.args[idx]?.required &&
        arg.defaultValue === b.args[idx]?.defaultValue,
    )
  );
}

export function areComposerDraftsEqual(a: ComposerDraft, b: ComposerDraft): boolean {
  if (a.commandId !== b.commandId || a.text !== b.text) return false;
  if (!areComposerSegmentsEqual(a.segments, b.segments)) return false;
  if (!areTemplateRefsEqual(a.template, b.template)) return false;
  if (!areStringRecordsEqual(a.templateArgs, b.templateArgs)) return false;
  if (!areStringArraysEqual(a.explicitSkills, b.explicitSkills)) return false;
  const aAtt = a.attachments ?? [];
  const bAtt = b.attachments ?? [];
  return aAtt.length === bAtt.length && aAtt.every((item, i) => item.id === bAtt[i]?.id);
}

export function hasActiveComposerCommand(draft: ComposerDraft): boolean {
  return (
    draft.commandId !== null ||
    draft.template !== undefined ||
    (draft.explicitSkills?.length ?? 0) > 0
  );
}

const SLASH_QUERY_RE = /^\/([^\s/]*)$/;
const SLASH_COMMAND_WITH_WHITESPACE_RE = /^\/([^\s/]+)[\t \r\n]+([\s\S]*)$/;
const PLAIN_SLASH_COMMAND_RE = /^\/([^\s/]+)(?:[\t \r\n]+([\s\S]*))?$/;
const SKILL_TOKEN_RE = /^skill:([A-Za-z0-9][A-Za-z0-9_-]{0,63})$/i;

function resolveSkillSlug(rawSlug: string, skills?: readonly SkillSummaryDto[]): string {
  if (!skills || skills.length === 0) return rawSlug;
  const exact = skills.find((item) => item.id === rawSlug);
  if (exact) return exact.id;
  const lower = rawSlug.toLowerCase();
  const ci = skills.find(
    (item) => item.id.toLowerCase() === lower || item.name.toLowerCase() === lower,
  );
  return ci ? ci.id : rawSlug;
}

function findTemplateByToken(
  rawToken: string,
  templates?: readonly TemplateSummaryDto[],
): TemplateSummaryDto | null {
  if (!templates || templates.length === 0 || isReservedTemplateSlug(rawToken)) {
    return null;
  }
  const lower = rawToken.toLowerCase();
  return filterSafeTemplates(templates).find((tpl) => tpl.id.toLowerCase() === lower) ?? null;
}

type ParsedSlashTarget =
  | { readonly kind: "command"; readonly command: SlashCommandDefinition; readonly rest: string }
  | { readonly kind: "skill"; readonly skillId: string; readonly rest: string }
  | { readonly kind: "template"; readonly template: TemplateSummaryDto; readonly rest: string };

function parseSlashTarget(
  rawText: string,
  assets: SlashCommandAssets | undefined,
  requireWhitespace: boolean,
): ParsedSlashTarget | null {
  const match = requireWhitespace
    ? SLASH_COMMAND_WITH_WHITESPACE_RE.exec(rawText)
    : PLAIN_SLASH_COMMAND_RE.exec(rawText.trim());
  if (!match) return null;
  const token = match[1] ?? "";
  const rest = match[2] ?? "";

  const matchedCommand = findCommandByToken(token);
  if (matchedCommand) {
    return { kind: "command", command: matchedCommand, rest };
  }
  const skillMatch = SKILL_TOKEN_RE.exec(token);
  if (skillMatch?.[1]) {
    return {
      kind: "skill",
      skillId: resolveSkillSlug(skillMatch[1], assets?.skills),
      rest,
    };
  }
  const matchedTemplate = findTemplateByToken(token, assets?.templates);
  if (matchedTemplate) {
    return { kind: "template", template: matchedTemplate, rest };
  }
  return null;
}

function toComposerTemplateRef(template: TemplateSummaryDto): ComposerTemplateRef {
  return {
    id: template.id,
    title: template.title,
    description: template.description,
    args: template.args,
    body: template.body,
  };
}

function buildInitialTemplateArgs(
  args: readonly TemplateArgSpecDto[],
): Readonly<Record<string, string>> | undefined {
  const next: Record<string, string> = {};
  let hasDefaults = false;
  for (const arg of args) {
    if (arg.defaultValue !== undefined) {
      next[arg.name] = arg.defaultValue;
      hasDefaults = true;
    }
  }
  return hasDefaults ? next : undefined;
}

export function draftForSlashCommand(
  commandId: SlashCommandId,
  attachments?: readonly PendingImageAttachment[],
): ComposerDraft {
  return {
    commandId,
    text: "",
    ...(attachments?.length ? { attachments } : {}),
  };
}

export function draftForTemplate(
  template: TemplateSummaryDto,
  text = "",
  attachments?: readonly PendingImageAttachment[],
): ComposerDraft {
  const templateArgs = buildInitialTemplateArgs(template.args);
  return {
    commandId: null,
    text,
    template: toComposerTemplateRef(template),
    ...(templateArgs ? { templateArgs } : {}),
    ...(attachments?.length ? { attachments } : {}),
  };
}

export function draftForExplicitSkill(
  skillId: string,
  text = "",
  attachments?: readonly PendingImageAttachment[],
): ComposerDraft {
  return {
    commandId: null,
    text,
    explicitSkills: [skillId],
    ...(attachments?.length ? { attachments } : {}),
  };
}

export function updateDraftTemplateArg(
  draft: ComposerDraft,
  argName: string,
  value: string,
): ComposerDraft {
  return {
    ...draft,
    templateArgs: {
      ...(draft.templateArgs ?? {}),
      [argName]: value,
    },
  };
}

export function clearDraftCommand(draft: ComposerDraft): ComposerDraft {
  return {
    ...plainDraft(draft.text),
    ...(draft.segments?.length ? { segments: draft.segments } : {}),
    ...(draft.attachments?.length ? { attachments: draft.attachments } : {}),
  };
}

export function hasMissingRequiredTemplateArgs(
  template: Pick<ComposerTemplateRef, "args">,
  templateArgs?: Readonly<Record<string, string>>,
): boolean {
  for (const arg of template.args) {
    if (!arg.required) continue;
    const raw =
      templateArgs && Object.hasOwn(templateArgs, arg.name)
        ? (templateArgs[arg.name] ?? "")
        : (arg.defaultValue ?? "");
    if (raw.trim() === "") {
      return true;
    }
  }
  return false;
}

/**
 * 仅普通态且文本满足单段 `/[^\s/]*` 时返回斜杠查询串（不含前导 `/`）；
 * 命令/模板/技能胶囊态或含多个 `/` 的路径（如 `/usr/local/bin`）返回 `null`，自动退出菜单。
 */
export function extractSlashQuery(draft: ComposerDraft): string | null {
  if (hasActiveComposerCommand(draft) || hasImageRefSegments(draft.segments)) return null;
  const match = SLASH_QUERY_RE.exec(draft.text);
  return match ? (match[1] ?? "") : null;
}

function carryDraftMetadata(
  draft: ComposerDraft,
  attachments: readonly PendingImageAttachment[] | undefined,
): Partial<ComposerDraft> {
  return {
    ...(draft.template ? { template: draft.template } : {}),
    ...(draft.templateArgs ? { templateArgs: draft.templateArgs } : {}),
    ...(draft.explicitSkills?.length ? { explicitSkills: draft.explicitSkills } : {}),
    ...(attachments?.length ? { attachments } : {}),
  };
}

/**
 * 响应文本框变更：
 * - 胶囊态下仅更新正文文本，保留当前命令/模板/技能及附件元数据；
 * - 普通态下识别 `/compact `、`/skill:<slug> ` 或已发现 `/<template> ` 后自动拆入结构化胶囊态；
 * - `/compact` 恒优先于同名模板，未知词或多段路径保持普通文本。
 */
export function applyComposerTextChange(
  currentDraft: ComposerDraft,
  nextText: string,
  assets?: SlashCommandAssets,
): ComposerDraft {
  if (hasActiveComposerCommand(currentDraft)) {
    return {
      commandId: currentDraft.commandId,
      text: nextText,
      ...carryDraftMetadata(currentDraft, currentDraft.attachments),
    };
  }
  const parsed = parseSlashTarget(nextText, assets, true);
  if (parsed?.kind === "command") {
    return {
      commandId: parsed.command.id,
      text: parsed.rest,
      ...(currentDraft.attachments?.length ? { attachments: currentDraft.attachments } : {}),
    };
  }
  if (parsed?.kind === "skill") {
    return draftForExplicitSkill(parsed.skillId, parsed.rest, currentDraft.attachments);
  }
  if (parsed?.kind === "template") {
    return draftForTemplate(parsed.template, parsed.rest, currentDraft.attachments);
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
  assets?: SlashCommandAssets,
): ComposerDraft {
  const attachments = nextAttachments ?? currentDraft.attachments;
  const normalized = normalizeComposerSegments(rawSegments);
  const text = serializeComposerSegments(normalized, attachments);

  if (!hasImageRefSegments(normalized)) {
    const baseDraft: ComposerDraft = {
      commandId: currentDraft.commandId,
      text: currentDraft.text,
      ...carryDraftMetadata(currentDraft, attachments),
    };
    return applyComposerTextChange(baseDraft, text, assets);
  }

  return {
    commandId: currentDraft.commandId,
    text,
    segments: normalized,
    ...carryDraftMetadata(currentDraft, attachments),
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
  if (!hasImageRefSegments(currentDraft.segments)) {
    return {
      commandId: currentDraft.commandId,
      text: currentDraft.text,
      ...carryDraftMetadata(currentDraft, nextAttachments),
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
    ...carryDraftMetadata(currentDraft, nextAttachments),
  };
}

/** 将普通态输入的精确/带参 `/<template>` 或 `/skill:<slug>` 实体化为带完整快照与规范技能 ID 的提交草稿。 */
export function materializePlainSlashDraft(
  draft: ComposerDraft,
  assets?: SlashCommandAssets,
): ComposerDraft {
  if (hasActiveComposerCommand(draft)) {
    return draft;
  }
  const parsed = parseSlashTarget(draft.text, assets, false);
  if (parsed?.kind === "template") {
    return draftForTemplate(parsed.template, parsed.rest, draft.attachments);
  }
  if (parsed?.kind === "skill") {
    return draftForExplicitSkill(parsed.skillId, parsed.rest, draft.attachments);
  }
  return draft;
}

/**
 * 单段未完整/未知斜杠输入（满足 `/[^\s/]*` 且非 `/compact`、非 `/skill:<slug>`、非已发现动态模板）
 * 返回 true，阻断回车与发送按钮提交，防误将未确认的斜杠文本发送给模型。
 */
export function isUnknownSingleSegmentSlash(
  draft: ComposerDraft,
  assets?: SlashCommandAssets,
): boolean {
  if (hasActiveComposerCommand(draft) || hasImageRefSegments(draft.segments)) return false;
  const trimmed = draft.text.trim();
  if (!SLASH_QUERY_RE.test(trimmed)) return false;
  return parseSlashTarget(trimmed, assets, false) === null;
}

export type ComposerSubmission =
  | { readonly kind: "command"; readonly commandId: SlashCommandId; readonly argsText: string }
  | {
      readonly kind: "message";
      readonly content: string;
      readonly explicitSkills?: readonly string[];
    }
  | {
      readonly kind: "blocked";
      readonly reason: "empty" | "unknown_command" | "missing_required_args";
    };

function resolveTemplateSubmission(
  template: Pick<ComposerTemplateRef, "args" | "body">,
  inputText: string,
  templateArgs: Readonly<Record<string, string>> | undefined,
  date: string | null | undefined,
  hasAttachments: boolean,
  explicitSkills?: readonly string[],
): ComposerSubmission {
  if (hasMissingRequiredTemplateArgs(template, templateArgs)) {
    return { kind: "blocked", reason: "missing_required_args" };
  }
  const expanded = expandPromptTemplate(template, {
    input: inputText,
    args: templateArgs,
    date: date ?? null,
  }).trim();
  if (expanded === "" && !hasAttachments) {
    return { kind: "blocked", reason: "empty" };
  }
  return {
    kind: "message",
    content: expanded,
    ...(explicitSkills?.length ? { explicitSkills: [...explicitSkills] } : {}),
  };
}

/**
 * 统一分派提交意图：
 * 1. 内置系统命令（`draft.commandId === "compact"`）优先执行，允许空参数；
 * 2. 快捷模板态校验必填参数并执行单遍变量展开为用户消息原文；
 * 3. 显式技能态透传 `explicitSkills`（无补充文本且无附件时回退 `/skill:<id>`）；
 * 4. 普通态兜底兼容整段粘贴 `/compact`、`/skill:<slug>` 与已发现模板；
 * 5. 单段未知 `/xxx` 阻断发送，多段路径与普通文本正常放行。
 */
export function resolveComposerSubmission(
  draft: ComposerDraft,
  assets?: SlashCommandAssets,
): ComposerSubmission {
  if (draft.commandId !== null) {
    return {
      kind: "command",
      commandId: draft.commandId,
      argsText: draft.text,
    };
  }

  const hasAttachments = (draft.attachments?.length ?? 0) > 0;

  if (draft.template) {
    return resolveTemplateSubmission(
      draft.template,
      draft.text,
      draft.templateArgs,
      assets?.date,
      hasAttachments,
      draft.explicitSkills,
    );
  }

  if (draft.explicitSkills && draft.explicitSkills.length > 0) {
    const trimmed = draft.text.trim();
    const content =
      trimmed !== ""
        ? trimmed
        : hasAttachments
          ? ""
          : draft.explicitSkills.map((id) => `/skill:${id}`).join(" ");
    return {
      kind: "message",
      content,
      explicitSkills: [...draft.explicitSkills],
    };
  }

  const trimmed = draft.text.trim();
  if (trimmed === "") {
    return hasAttachments ? { kind: "message", content: "" } : { kind: "blocked", reason: "empty" };
  }

  const target = parseSlashTarget(trimmed, assets, false);
  if (target?.kind === "command") {
    return { kind: "command", commandId: target.command.id, argsText: target.rest };
  }
  if (target?.kind === "skill") {
    const rest = target.rest.trim();
    const content = rest !== "" ? rest : hasAttachments ? "" : `/skill:${target.skillId}`;
    return {
      kind: "message",
      content,
      explicitSkills: [target.skillId],
    };
  }
  if (target?.kind === "template") {
    return resolveTemplateSubmission(
      target.template,
      target.rest,
      buildInitialTemplateArgs(target.template.args),
      assets?.date,
      hasAttachments,
    );
  }

  if (isUnknownSingleSegmentSlash(draft, assets)) {
    return { kind: "blocked", reason: "unknown_command" };
  }
  return { kind: "message", content: trimmed };
}
