import type { ProtocolKind, ProviderProfileDto } from "@/types/ipc-provider";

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

// 首页模型切换浮层的分组筛选：优先匹配模型 ID，若无直接命中则联合服务商名称/预设/协议名匹配（支持多词 AND）。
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

    const profileHaystacks = [profile.name, profile.preset, PROTOCOL_SHORT[profile.protocol]];
    if (allModels.length === 0) {
      if (matchesAllTokens(tokens, ...profileHaystacks)) {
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
      matchesAllTokens(tokens, ...profileHaystacks, model),
    );
    if (combinedMatches.length > 0) {
      groups.push({ profile, allModels, visibleModels: combinedMatches });
    }
  }

  return groups;
}
