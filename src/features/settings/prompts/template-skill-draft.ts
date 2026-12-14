import { expandTemplateBody } from "@/shared/prompt-template";
import type {
  PromptAssetSaveInput,
  PromptAssetScope,
  SkillInvocationMode,
  SkillSummaryDto,
  TemplateArgSpecDto,
  TemplateSummaryDto,
} from "@/types/ipc-prompts";

import {
  generateUniqueAssetSlug,
  hasControlChars,
  splitAssetsByScope,
  validateAssetSlug,
} from "./prompt-asset-draft";

const TEMPLATE_ARG_NAME_RE = /^[A-Za-z0-9][A-Za-z0-9_-]{0,63}$/;

export interface TemplateArgDraft {
  key: string;
  name: string;
  label: string;
  description: string;
  defaultValue: string;
  required: boolean;
}

export interface TemplateDraft {
  id: string;
  idTouched: boolean;
  title: string;
  description: string;
  args: TemplateArgDraft[];
  body: string;
}

export function createEmptyTemplateArgDraft(seq: number): TemplateArgDraft {
  return {
    key: `arg-${seq}`,
    name: "",
    label: "",
    description: "",
    defaultValue: "",
    required: false,
  };
}

export function generateTemplateSlug(
  rawTitle: string,
  existingGlobalIds: readonly string[],
): string {
  return generateUniqueAssetSlug(rawTitle, [...existingGlobalIds, "compact", "skill"], "template");
}

export function createTemplateDraft(templates: readonly TemplateSummaryDto[]): TemplateDraft {
  const globalIds = templates.filter((t) => t.scope === "global").map((t) => t.id);
  return {
    id: generateTemplateSlug("", globalIds),
    idTouched: false,
    title: "",
    description: "",
    args: [],
    body: "",
  };
}

export function createEditTemplateDraft(template: TemplateSummaryDto): TemplateDraft {
  return {
    id: template.id,
    idTouched: true,
    title: template.title,
    description: template.description,
    args: template.args.map((arg, index) => ({
      key: `arg-${index}-${arg.name}`,
      name: arg.name,
      label: arg.label ?? "",
      description: arg.description ?? "",
      defaultValue: arg.defaultValue ?? "",
      required: arg.required,
    })),
    body: template.body,
  };
}

export function buildSaveTemplateInput(
  draft: TemplateDraft,
  isNew: boolean,
  existingGlobalIds: readonly string[],
): { ok: true; input: PromptAssetSaveInput } | { ok: false; message: string } {
  const id = draft.id.trim();
  const slugErr = validateAssetSlug(id, "template");
  if (slugErr) {
    return { ok: false, message: slugErr };
  }
  if (isNew && existingGlobalIds.includes(id)) {
    return { ok: false, message: `模板 ID「${id}」已存在，请更换标识` };
  }
  const title = draft.title.trim();
  if (!title) {
    return { ok: false, message: "请输入模板标题" };
  }
  if (hasControlChars(title)) {
    return { ok: false, message: "模板标题不能包含换行或控制字符" };
  }
  if (!draft.body.trim()) {
    return { ok: false, message: "请输入模板正文内容" };
  }

  const seenArgs = new Set<string>();
  const args: TemplateArgSpecDto[] = [];
  for (const rawArg of draft.args) {
    const name = rawArg.name.trim();
    if (!name) {
      return { ok: false, message: "请填写全部已添加参数的变量名，或移除空白参数行" };
    }
    if (!TEMPLATE_ARG_NAME_RE.test(name)) {
      return {
        ok: false,
        message: `参数变量名「${name}」格式非法，须以英文字母或数字开头，仅含字母、数字、下划线或连字符`,
      };
    }
    if (seenArgs.has(name)) {
      return { ok: false, message: `参数变量名「${name}」重复，请修改` };
    }
    seenArgs.add(name);

    const label = rawArg.label.trim();
    const description = rawArg.description.trim();
    const defaultValue = rawArg.defaultValue.trim();
    if (hasControlChars(label) || hasControlChars(description)) {
      return { ok: false, message: `参数「${name}」的显示标签或说明不能包含换行或控制字符` };
    }
    args.push({
      name,
      required: rawArg.required,
      ...(label ? { label } : {}),
      ...(description ? { description } : {}),
      ...(defaultValue ? { defaultValue } : {}),
    });
  }

  return {
    ok: true,
    input: {
      kind: "template",
      id,
      title,
      description: draft.description.trim(),
      args,
      body: draft.body,
    },
  };
}

export function splitSkillsByScope(skills: readonly SkillSummaryDto[]): {
  globalSkills: SkillSummaryDto[];
  readonlySkills: SkillSummaryDto[];
} {
  const { globalItems, readonlyItems } = splitAssetsByScope(skills);
  return { globalSkills: globalItems, readonlySkills: readonlyItems };
}

export function splitTemplatesByScope(templates: readonly TemplateSummaryDto[]): {
  globalTemplates: TemplateSummaryDto[];
  workspaceTemplates: TemplateSummaryDto[];
} {
  const { globalItems, readonlyItems } = splitAssetsByScope(templates);
  return { globalTemplates: globalItems, workspaceTemplates: readonlyItems };
}

const SCOPE_LABELS: Readonly<Record<PromptAssetScope, string>> = {
  builtin: "内置只读",
  global: "全局",
  workspace: "工作区只读",
  capability_pack: "能力包只读",
};

export function formatSkillScopeLabel(scope: PromptAssetScope): string {
  return SCOPE_LABELS[scope];
}

export function formatSkillInvocationLabel(invocation: SkillInvocationMode): string {
  return invocation === "manual_only" ? "仅手动" : "自动";
}

export function buildTemplatePreviewText(
  body: string,
  args: readonly TemplateArgDraft[],
  sampleInput: string,
  sampleArgValues: Readonly<Record<string, string>>,
  date?: string | null,
): string {
  const argSpecs: TemplateArgSpecDto[] = [];
  for (const item of args) {
    const name = item.name.trim();
    if (!name) continue;
    const trimmedDefault = item.defaultValue.trim();
    argSpecs.push({
      name,
      required: item.required,
      ...(trimmedDefault ? { defaultValue: trimmedDefault } : {}),
    });
  }
  const activeArgs: Record<string, string> = {};
  for (const spec of argSpecs) {
    if (Object.hasOwn(sampleArgValues, spec.name) && sampleArgValues[spec.name] !== "") {
      activeArgs[spec.name] = sampleArgValues[spec.name] ?? "";
    }
  }
  return expandTemplateBody(
    body,
    {
      input: sampleInput,
      args: activeArgs,
      ...(date !== undefined ? { date } : {}),
    },
    argSpecs,
  );
}
