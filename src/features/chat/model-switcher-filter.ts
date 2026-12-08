import type {
  ModelRefDto,
  ProtocolKind,
  ProviderProfileDto,
  ReasoningEffort,
} from "@/types/ipc-provider";

export const FAVORITES_TAB = "__favorites__";
export const RECENT_TAB = "__recent__";

export const REASONING_EFFORT_LABELS: Record<ReasoningEffort, string> = {
  none: "关闭",
  minimal: "最低",
  low: "低",
  medium: "中",
  high: "高",
  xhigh: "极高",
  max: "最高",
};

export function formatEffortLabel(effort: ReasoningEffort | null | undefined): string {
  return effort ? REASONING_EFFORT_LABELS[effort] : "默认";
}

export const PROTOCOL_SHORT: Record<ProtocolKind, string> = {
  anthropic_messages: "Anthropic",
  openai_chat_completions: "OpenAI Chat",
  openai_responses: "OpenAI Responses",
};

export interface FilteredProviderGroup {
  profile: ProviderProfileDto;
  allModels: string[];
  visibleModels: string[];
}

export interface ResolvedModelEntry {
  key: string;
  profile: ProviderProfileDto;
  model: string;
}

export function modelRefKey(profileId: string, model: string): string {
  return `${profileId}:${model}`;
}

export function profileAvailableModels(profile: ProviderProfileDto): string[] {
  const seen = new Set<string>();
  const out: string[] = [];
  for (const model of [...profile.syncedModels, ...profile.customModels]) {
    if (!seen.has(model)) {
      seen.add(model);
      out.push(model);
    }
  }
  return out;
}

export function tokenizeModelQuery(query: string): string[] {
  return query
    .trim()
    .toLowerCase()
    .split(/\s+/)
    .filter((token) => token.length > 0);
}

function matchesAllTokens(tokens: readonly string[], ...haystacks: readonly string[]): boolean {
  if (tokens.length === 0) return true;
  const corpus = haystacks.join(" ").toLowerCase();
  const compactCorpus = corpus.replace(/\s+/g, "");
  return tokens.every((token) => corpus.includes(token) || compactCorpus.includes(token));
}

function providerHaystacks(profile: ProviderProfileDto): readonly string[] {
  return [profile.name, profile.preset, PROTOCOL_SHORT[profile.protocol]];
}

// 首页模型切换浮层的全局搜索：优先匹配模型 ID，若无直接命中则联合服务商名称/预设/协议名匹配（支持多词 AND）。
export function filterModelSwitcherGroups(
  profiles: readonly ProviderProfileDto[],
  query: string,
): FilteredProviderGroup[] {
  const tokens = tokenizeModelQuery(query);
  const groups: FilteredProviderGroup[] = [];

  for (const profile of profiles) {
    const allModels = profileAvailableModels(profile);
    if (tokens.length === 0) {
      groups.push({ profile, allModels, visibleModels: allModels });
      continue;
    }

    const haystacks = providerHaystacks(profile);
    if (allModels.length === 0) {
      if (matchesAllTokens(tokens, ...haystacks)) {
        groups.push({ profile, allModels, visibleModels: [] });
      }
      continue;
    }

    const directModelMatches = allModels.filter((model) => matchesAllTokens(tokens, model));
    if (directModelMatches.length > 0) {
      groups.push({ profile, allModels, visibleModels: directModelMatches });
      continue;
    }

    const combinedMatches = allModels.filter((model) =>
      matchesAllTokens(tokens, ...haystacks, model),
    );
    if (combinedMatches.length > 0) {
      groups.push({ profile, allModels, visibleModels: combinedMatches });
    }
  }

  return groups;
}

// 左侧栏独立筛选服务商：按服务商名称、预设标识与协议简称执行多词 AND 匹配。
export function filterProviderProfiles(
  profiles: readonly ProviderProfileDto[],
  query: string,
): ProviderProfileDto[] {
  const tokens = tokenizeModelQuery(query);
  if (tokens.length === 0) return [...profiles];
  return profiles.filter((profile) => matchesAllTokens(tokens, ...providerHaystacks(profile)));
}

// 右侧单个服务商内部独立筛选模型：按模型 ID 执行多词 AND 匹配。
export function filterProfileModels(models: readonly string[], query: string): string[] {
  const tokens = tokenizeModelQuery(query);
  if (tokens.length === 0) return [...models];
  return models.filter((model) => matchesAllTokens(tokens, model));
}

// 将持久化的收藏/最近使用引用解析为当前有效服务商下的可展示模型条目（保序去重、忽略悬空引用）。
export function resolveModelEntries(
  profiles: readonly ProviderProfileDto[],
  refs: readonly ModelRefDto[],
): ResolvedModelEntry[] {
  const byId = new Map<string, { profile: ProviderProfileDto; models: Set<string> }>();
  for (const profile of profiles) {
    byId.set(profile.id, { profile, models: new Set(profileAvailableModels(profile)) });
  }
  const seen = new Set<string>();
  const out: ResolvedModelEntry[] = [];
  for (const ref of refs) {
    const entry = byId.get(ref.profileId);
    if (!entry || !entry.models.has(ref.model)) continue;
    const key = modelRefKey(ref.profileId, ref.model);
    if (seen.has(key)) continue;
    seen.add(key);
    out.push({ key, profile: entry.profile, model: ref.model });
  }
  return out;
}

// 在收藏或最近使用标签内执行局部筛选：优先匹配模型 ID，亦支持联合服务商名称/协议筛选。
export function filterResolvedModelEntries(
  entries: readonly ResolvedModelEntry[],
  query: string,
): ResolvedModelEntry[] {
  const tokens = tokenizeModelQuery(query);
  if (tokens.length === 0) return [...entries];
  return entries.filter((entry) =>
    matchesAllTokens(tokens, entry.model, ...providerHaystacks(entry.profile)),
  );
}
