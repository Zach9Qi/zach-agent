import { describe, expect, it } from "vitest";

import type { ProviderProfileDto } from "@/types/ipc-provider";

import { filterModelSwitcherGroups, profileAvailableModels } from "./model-switcher-filter";

function makeProfile(overrides: Partial<ProviderProfileDto> & { id: string; name: string }): ProviderProfileDto {
  return {
    preset: "custom",
    protocol: "openai_chat_completions",
    baseUrl: "https://example.com",
    maxOutputTokens: null,
    syncedModels: [],
    customModels: [],
    reasoningEfforts: {},
    supportedReasoningEfforts: ["low", "medium", "high"],
    supportsModelListing: true,
    apiKeyConfigured: true,
    ...overrides,
  };
}

describe("model-switcher-filter 纯函数筛选与去重", () => {
  const profiles: ProviderProfileDto[] = [
    makeProfile({
      id: "self-relay",
      name: "自用中转",
      preset: "custom",
      protocol: "anthropic_messages",
      syncedModels: ["claude-sonnet-4-5", "claude-opus-4-6", "gpt-5"],
      customModels: ["claude-sonnet-4-5", "custom-alpha"],
    }),
    makeProfile({
      id: "openai-main",
      name: "OpenAI 官方",
      preset: "openai",
      protocol: "openai_responses",
      syncedModels: ["gpt-5", "o4-mini"],
    }),
    makeProfile({
      id: "empty-gw",
      name: "空网关",
      preset: "custom",
      protocol: "openai_chat_completions",
      syncedModels: [],
      customModels: [],
    }),
  ];

  it("合并 syncedModels 与 customModels 并保序去重", () => {
    expect(profileAvailableModels(profiles[0] as ProviderProfileDto)).toEqual([
      "claude-sonnet-4-5",
      "claude-opus-4-6",
      "gpt-5",
      "custom-alpha",
    ]);
  });

  it("空查询返回全部服务商与全部模型", () => {
    const groups = filterModelSwitcherGroups(profiles, "   ");
    expect(groups.map((g) => g.profile.id)).toEqual(["self-relay", "openai-main", "empty-gw"]);
    expect(groups[0]?.visibleModels).toEqual([
      "claude-sonnet-4-5",
      "claude-opus-4-6",
      "gpt-5",
      "custom-alpha",
    ]);
    expect(groups[2]?.visibleModels).toEqual([]);
  });

  it("按模型 ID 大小写不敏感匹配并隐藏无命中服务商", () => {
    const groups = filterModelSwitcherGroups(profiles, "OPUS");
    expect(groups).toHaveLength(1);
    expect(groups[0]?.profile.id).toBe("self-relay");
    expect(groups[0]?.visibleModels).toEqual(["claude-opus-4-6"]);
    expect(groups[0]?.allModels).toHaveLength(4);
  });

  it("直接命中模型 ID 时优先仅保留命中模型，不把同服务商无关模型带出", () => {
    const claudeNamed = [
      makeProfile({
        id: "claude-mix",
        name: "Claude 聚合",
        syncedModels: ["claude-sonnet-4-5", "gpt-5"],
      }),
    ];
    const groups = filterModelSwitcherGroups(claudeNamed, "claude");
    expect(groups).toHaveLength(1);
    expect(groups[0]?.visibleModels).toEqual(["claude-sonnet-4-5"]);
  });

  it("无模型直接命中时支持按服务商名称/协议与多词 AND（服务商 + 模型）筛选，空模型服务商按名称命中", () => {
    // 仅搜服务商名称 -> 展开该服务商全部模型。
    const byProvider = filterModelSwitcherGroups(profiles, "自用");
    expect(byProvider.map((g) => g.profile.id)).toEqual(["self-relay"]);
    expect(byProvider[0]?.visibleModels).toHaveLength(4);

    // 多词 AND：服务商 + 模型关键字 -> 仅命中指定服务商下的目标模型。
    const combined = filterModelSwitcherGroups(profiles, "openai gpt-5");
    expect(combined.map((g) => g.profile.id)).toEqual(["openai-main"]);
    expect(combined[0]?.visibleModels).toEqual(["gpt-5"]);

    // 零模型服务商在按服务商名搜索时保留，按无关词搜索时隐藏。
    const emptyMatched = filterModelSwitcherGroups(profiles, "空网关");
    expect(emptyMatched.map((g) => g.profile.id)).toEqual(["empty-gw"]);
    expect(emptyMatched[0]?.visibleModels).toEqual([]);

    expect(filterModelSwitcherGroups(profiles, "no-such-model")).toEqual([]);
  });
});
