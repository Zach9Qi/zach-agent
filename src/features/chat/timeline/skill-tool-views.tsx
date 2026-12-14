// 技能只读工具详情视图（load_skill / read_skill_resource）：沿用 ToolDetailFrame / CodeSurface 单层语义容器，零框套框。

import { CodeSurface } from "./code-surface";
import {
  parseSkillBoundedTextOutput,
  type ParsedSkillLoadMeta,
  type ParsedSkillResourceMeta,
} from "./tool-output-parsers";
import { FramedTextDetail } from "./tool-result-views";

const SKILL_SOURCE_LABELS: Readonly<Record<string, string>> = {
  builtin: "内置",
  user_global: "用户全局",
  workspace: "工作区",
  capability_pack: "能力包",
};

function joinMetaParts(parts: readonly (string | undefined)[]): string | undefined {
  const text = parts.filter((part): part is string => Boolean(part)).join(" · ");
  return text.length > 0 ? text : undefined;
}

function SkillBoundedDetail({
  headerLabel,
  headerMeta,
  languageHint,
  emptyText,
  raw,
  placeholder,
  isError,
}: {
  headerLabel: string;
  headerMeta: string | undefined;
  languageHint: string | undefined;
  emptyText: string;
  raw: string | undefined;
  placeholder: string;
  isError: boolean;
}) {
  if (isError || raw === undefined) {
    const fallbackText = raw && raw.trim().length > 0 ? raw : placeholder;
    return (
      <FramedTextDetail
        text={fallbackText}
        headerLabel={headerLabel}
        headerMeta={headerMeta}
        copyText={raw && raw.trim().length > 0 ? raw : undefined}
      />
    );
  }
  if (raw.trim() === "") {
    return <FramedTextDetail text={emptyText} headerLabel={headerLabel} headerMeta={headerMeta} />;
  }
  const parsed = parseSkillBoundedTextOutput(raw);
  return (
    <CodeSurface
      code={parsed.body}
      languageHint={languageHint}
      showLineNumbers={false}
      headerLabel={headerLabel}
      headerMeta={headerMeta}
      copyText={parsed.body}
      copyLabel="复制内容"
      footerNotice={parsed.truncatedNotice}
    />
  );
}

export function SkillLoadDetailView({
  skillName,
  meta,
  raw,
  placeholder,
  isError,
}: {
  skillName: string | undefined;
  meta: ParsedSkillLoadMeta | null;
  raw: string | undefined;
  placeholder: string;
  isError: boolean;
}) {
  const headerLabel = meta?.displayName ?? meta?.skillId ?? skillName ?? "技能指令";
  const headerMeta = joinMetaParts([
    meta?.skillId && meta.skillId !== headerLabel ? meta.skillId : undefined,
    meta?.source ? (SKILL_SOURCE_LABELS[meta.source] ?? meta.source) : undefined,
    meta?.sourcePath,
    meta?.truncated ? "已截断" : undefined,
  ]);
  return (
    <SkillBoundedDetail
      headerLabel={headerLabel}
      headerMeta={headerMeta}
      languageHint={meta?.sourcePath ?? "SKILL.md"}
      emptyText="空指令正文"
      raw={raw}
      placeholder={placeholder}
      isError={isError}
    />
  );
}

export function SkillResourceDetailView({
  skillId,
  resourcePath,
  meta,
  raw,
  placeholder,
  isError,
}: {
  skillId: string | undefined;
  resourcePath: string | undefined;
  meta: ParsedSkillResourceMeta | null;
  raw: string | undefined;
  placeholder: string;
  isError: boolean;
}) {
  const effectivePath = meta?.relativePath ?? resourcePath;
  const effectiveSkillId = meta?.skillId ?? skillId;
  const skillSummary =
    meta?.displayName && effectiveSkillId && meta.displayName !== effectiveSkillId
      ? `${meta.displayName} (${effectiveSkillId})`
      : (meta?.displayName ?? effectiveSkillId);
  const headerLabel = effectivePath ?? skillSummary ?? "技能参考";
  const headerMeta = joinMetaParts([
    effectivePath ? skillSummary : undefined,
    meta?.truncated ? "已截断" : undefined,
  ]);
  return (
    <SkillBoundedDetail
      headerLabel={headerLabel}
      headerMeta={headerMeta}
      languageHint={effectivePath}
      emptyText="空文件"
      raw={raw}
      placeholder={placeholder}
      isError={isError}
    />
  );
}
