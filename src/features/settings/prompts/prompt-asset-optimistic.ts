import type {
  PromptAssetDeleteInput,
  PromptAssetSaveInput,
  PromptAssetsSnapshotDto,
  TemplateSummaryDto,
  UpdatePromptSettingsInput,
} from "@/types/ipc-prompts";

/** 规范化工作区根路径，空白字符串视为未绑定工作区。 */
export function normalizeWorkspaceRoot(value?: string | null): string | null {
  const trimmed = value?.trim();
  return trimmed ? trimmed : null;
}

/** 根据 ID 与作用域原地更新或追加资产列表项。 */
export function upsertById<T extends { id: string; scope: string }>(
  items: readonly T[],
  nextItem: T,
): T[] {
  const index = items.findIndex((item) => item.id === nextItem.id && item.scope === nextItem.scope);
  if (index === -1) {
    return [...items, nextItem];
  }
  const next = [...items];
  next[index] = nextItem;
  return next;
}

/** 乐观应用提示词全局设置变更。 */
export function applyOptimisticSettings(
  prev: PromptAssetsSnapshotDto,
  input: UpdatePromptSettingsInput,
): PromptAssetsSnapshotDto {
  const presetId = input.defaultPresetId?.trim();
  return {
    ...prev,
    settings: {
      ...(presetId ? { defaultPresetId: presetId } : {}),
      externalInstructionsEnabled: input.externalInstructionsEnabled,
      extendedPromptCacheTtl: input.extendedPromptCacheTtl,
    },
  };
}

/** 乐观应用画像、预设、规则或快捷模板保存。 */
export function applyOptimisticSave(
  prev: PromptAssetsSnapshotDto,
  input: PromptAssetSaveInput,
): PromptAssetsSnapshotDto {
  if (input.kind === "profile") {
    return {
      ...prev,
      profile: {
        enabled: input.enabled,
        body: input.body,
        sourcePath: prev.profile?.sourcePath ?? "profile.md",
      },
    };
  }
  if (input.kind === "preset") {
    const existing = prev.presets.find((item) => item.id === input.id && item.scope === "global");
    const nextPreset = {
      id: input.id,
      name: input.name,
      description: input.description,
      scope: "global" as const,
      readonly: false,
      enabled: input.enabled,
      body: input.body,
      ...(existing?.sourcePath ? { sourcePath: existing.sourcePath } : {}),
      ...(input.defaultModel ? { defaultModel: input.defaultModel } : {}),
      ...(input.defaultReasoningEffort
        ? { defaultReasoningEffort: input.defaultReasoningEffort }
        : {}),
      ...(input.defaultApprovalMode ? { defaultApprovalMode: input.defaultApprovalMode } : {}),
      ...(input.allowedTools && input.allowedTools.length > 0
        ? { allowedTools: [...input.allowedTools] }
        : {}),
      ...(input.allowedSkills && input.allowedSkills.length > 0
        ? { allowedSkills: [...input.allowedSkills] }
        : {}),
    };
    const clearDefault = !input.enabled && prev.settings.defaultPresetId === input.id;
    return {
      ...prev,
      settings: clearDefault
        ? {
            externalInstructionsEnabled: prev.settings.externalInstructionsEnabled,
            extendedPromptCacheTtl: prev.settings.extendedPromptCacheTtl,
          }
        : prev.settings,
      presets: upsertById(prev.presets, nextPreset),
    };
  }
  if (input.kind === "rule") {
    const existing = prev.rules.find((item) => item.id === input.id && item.scope === "global");
    const nextRule = {
      id: input.id,
      title: input.title,
      description: input.description,
      enabled: input.enabled,
      scope: "global" as const,
      readonly: false,
      sourcePath: existing?.sourcePath ?? `rules/${input.id}.md`,
      paths: [...input.paths],
      body: input.body,
    };
    return {
      ...prev,
      rules: upsertById(prev.rules, nextRule),
    };
  }
  const existing = prev.templates.find((item) => item.id === input.id && item.scope === "global");
  const nextTemplate: TemplateSummaryDto = {
    id: input.id,
    title: input.title,
    description: input.description,
    scope: "global",
    readonly: false,
    sourcePath: existing?.sourcePath ?? `templates/${input.id}.md`,
    args: input.args.map((arg) => ({ ...arg })),
    body: input.body,
  };
  return {
    ...prev,
    templates: upsertById(prev.templates, nextTemplate),
  };
}

/** 乐观应用全局资产删除并联动清理失效默认预设。 */
export function applyOptimisticDelete(
  prev: PromptAssetsSnapshotDto,
  input: PromptAssetDeleteInput,
): PromptAssetsSnapshotDto {
  if (input.kind === "profile") {
    const next = { ...prev };
    delete next.profile;
    return next;
  }
  const scopeFilter = input.scope ?? null;
  const matchesTarget = (item: { id: string; scope: string; readonly: boolean }) =>
    item.id === input.id &&
    (scopeFilter ? item.scope === scopeFilter : item.scope === "global") &&
    !item.readonly;
  if (input.kind === "preset") {
    const clearDefault = prev.settings.defaultPresetId === input.id;
    return {
      ...prev,
      settings: clearDefault
        ? {
            externalInstructionsEnabled: prev.settings.externalInstructionsEnabled,
            extendedPromptCacheTtl: prev.settings.extendedPromptCacheTtl,
          }
        : prev.settings,
      presets: prev.presets.filter((item) => !matchesTarget(item)),
    };
  }
  if (input.kind === "rule") {
    return { ...prev, rules: prev.rules.filter((item) => !matchesTarget(item)) };
  }
  if (input.kind === "skill") {
    return { ...prev, skills: prev.skills.filter((item) => !matchesTarget(item)) };
  }
  return { ...prev, templates: prev.templates.filter((item) => !matchesTarget(item)) };
}

/** 在后端 save/delete 仅回传全局快照时暂留既有工作区只读资产并标记补拉。 */
export function mergeWorkspaceContextIfOmitted(
  serverSnap: PromptAssetsSnapshotDto,
  previousSnap: PromptAssetsSnapshotDto | null,
  expectedWorkspaceRoot: string | null,
): { merged: PromptAssetsSnapshotDto; needsWorkspaceRefresh: boolean } {
  if (!expectedWorkspaceRoot || serverSnap.workspaceRoot === expectedWorkspaceRoot) {
    return { merged: serverSnap, needsWorkspaceRefresh: false };
  }
  if (!previousSnap || previousSnap.workspaceRoot !== expectedWorkspaceRoot) {
    return { merged: serverSnap, needsWorkspaceRefresh: true };
  }
  return {
    merged: {
      ...serverSnap,
      workspaceRoot: previousSnap.workspaceRoot,
      workspaceTrusted: previousSnap.workspaceTrusted,
      rules: [
        ...serverSnap.rules.filter((r) => r.scope !== "workspace"),
        ...previousSnap.rules.filter((r) => r.scope === "workspace"),
      ],
      skills: [
        ...serverSnap.skills.filter((s) => s.scope !== "workspace"),
        ...previousSnap.skills.filter((s) => s.scope === "workspace"),
      ],
      templates: [
        ...serverSnap.templates.filter((t) => t.scope !== "workspace"),
        ...previousSnap.templates.filter((t) => t.scope === "workspace"),
      ],
    },
    needsWorkspaceRefresh: true,
  };
}

/** 根据保存/删除负载解析对应的前端错误域。 */
export function resolveAssetDomain(kind: PromptAssetDeleteInput["kind"]) {
  return kind;
}
