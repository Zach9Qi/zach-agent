import type { TemplateArgSpecDto, TemplateSummaryDto } from "@/types/ipc-prompts";

/** 保留的系统斜杠命令名黑名单（禁止与内置 `/compact` 或 `/skill:<name>` 冲突）。 */
const RESERVED_TEMPLATE_SLUGS: ReadonlySet<string> = new Set(["compact", "skill"]);

const YYYY_MM_DD_RE = /^\d{4}-\d{2}-\d{2}$/;

export interface ExpandTemplateInput {
  readonly input: string;
  readonly date?: string | null;
  readonly args?: Readonly<Record<string, string>> | undefined;
}

/** 判断给定模板 slug 是否命中系统斜杠命令保留黑名单（大小写不敏感）。 */
export function isReservedTemplateSlug(slug: string): boolean {
  return RESERVED_TEMPLATE_SLUGS.has(slug.trim().toLowerCase());
}

/** 过滤掉与内置保留命令冲突的模板（防御性兜底，确保 `/compact` 与 `/skill:` 永不被劫持）。 */
export function filterSafeTemplates(
  templates: readonly TemplateSummaryDto[],
): TemplateSummaryDto[] {
  return templates.filter((tpl) => !isReservedTemplateSlug(tpl.id));
}

function formatLocalDate(now: Date): string {
  const year = String(now.getFullYear()).padStart(4, "0");
  const month = String(now.getMonth() + 1).padStart(2, "0");
  const day = String(now.getDate()).padStart(2, "0");
  return `${year}-${month}-${day}`;
}

function resolveSafeDate(explicit?: string | null): string {
  if (explicit) {
    const trimmed = explicit.trim();
    const prefix = trimmed.slice(0, 10);
    if (
      YYYY_MM_DD_RE.test(prefix) &&
      (trimmed.length === 10 || trimmed[10] === "T" || trimmed[10] === " ")
    ) {
      return prefix;
    }
  }
  return formatLocalDate(new Date());
}

/**
 * 对模板正文执行严格单遍变量展开（与 `crates/prompt-kit/src/templates.rs` 同口径）：
 * - 支持 `{{input}}`、`{{date}}` 与具名参数 `{{argName}}`（未传入时回退到 `defaultValue`）；
 * - 替换值绝不二次扫描防变量注入，未知或格式不完整占位符原样保留。
 */
export function expandTemplateBody(
  body: string,
  input: ExpandTemplateInput,
  argSpecs: readonly TemplateArgSpecDto[] = [],
): string {
  const safeDate = resolveSafeDate(input.date);
  let out = "";
  let cursor = 0;

  while (cursor < body.length) {
    const open = body.indexOf("{{", cursor);
    if (open === -1) {
      out += body.slice(cursor);
      break;
    }
    out += body.slice(cursor, open);

    const restStart = open + 2;
    const close = body.indexOf("}}", restStart);
    if (close === -1) {
      out += body.slice(open);
      break;
    }

    const inside = body.slice(restStart, close);
    const nestedRel = inside.indexOf("{{");
    if (nestedRel !== -1) {
      out += body.slice(open, restStart + nestedRel);
      cursor = restStart + nestedRel;
      continue;
    }
    if (inside.includes("\n") || inside.includes("\r")) {
      out += body.slice(open, restStart);
      cursor = restStart;
      continue;
    }

    const key = inside.trim();
    const tokenEnd = close + 2;
    if (key === "input") {
      out += input.input;
    } else if (key === "date") {
      out += safeDate;
    } else if (key !== "" && !/\s/.test(key)) {
      const provided =
        input.args && Object.hasOwn(input.args, key) ? input.args[key] : undefined;
      const fallback = argSpecs.find((spec) => spec.name === key)?.defaultValue;
      const val = provided !== undefined ? provided : fallback;
      out += val !== undefined ? val : body.slice(open, tokenEnd);
    } else {
      out += body.slice(open, tokenEnd);
    }
    cursor = tokenEnd;
  }

  return out;
}

/** 对快捷模板执行单遍变量展开，自动消费 `template.args` 中声明的 `defaultValue`。 */
export function expandPromptTemplate(
  template: { readonly body: string; readonly args: readonly TemplateArgSpecDto[] },
  input: ExpandTemplateInput,
): string {
  return expandTemplateBody(template.body, input, template.args);
}
