// @vitest-environment node
import { describe, expect, it } from "vitest";

import { splitModelNameParts } from "@/shared/model-name-parts";
import { profileAvailableModels } from "@/shared/provider-models";
import type { ProviderProfileDto } from "@/types/ipc-provider";

import {
  filterModelSwitcherGroups,
  filterProfileModels,
  filterProviderProfiles,
  filterResolvedModelEntries,
  resolveModelEntries,
} from "./model-switcher/model-switcher-filter";

function makeProfile(
  overrides: Partial<ProviderProfileDto> & { id: string; name: string },
): ProviderProfileDto {
  return {
    preset: "custom",
    protocol: "openai_chat_completions",
    baseUrl: "https://example.com",
    maxOutputTokens: null,
    syncedModels: [],
    customModels: [],
    supportsModelListing: true,
    apiKeyConfigured: true,
    modelOverrides: {},
    resolvedModels: {},
    ...overrides,
  };
}

describe("model-switcher-filter 纯函数筛选、去重、引用解析与模型名层级拆解", () => {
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

  it("全局搜索：空查询返回全量，命中模型优先仅保留命中模型，支持多词 AND 与零模型服务商", () => {
    const all = filterModelSwitcherGroups(profiles, "   ");
    expect(all.map((g) => g.profile.id)).toEqual(["self-relay", "openai-main", "empty-gw"]);

    const byModel = filterModelSwitcherGroups(profiles, "OPUS");
    expect(byModel).toHaveLength(1);
    expect(byModel[0]?.profile.id).toBe("self-relay");
    expect(byModel[0]?.visibleModels).toEqual(["claude-opus-4-6"]);
    expect(byModel[0]?.allModels).toHaveLength(4);

    const claudeNamed = [
      makeProfile({
        id: "claude-mix",
        name: "Claude 聚合",
        syncedModels: ["claude-sonnet-4-5", "gpt-5"],
      }),
    ];
    expect(filterModelSwitcherGroups(claudeNamed, "claude")[0]?.visibleModels).toEqual([
      "claude-sonnet-4-5",
    ]);

    expect(filterModelSwitcherGroups(profiles, "自用")[0]?.visibleModels).toHaveLength(4);
    const combined = filterModelSwitcherGroups(profiles, "openai gpt-5");
    expect(combined.map((g) => g.profile.id)).toEqual(["openai-main"]);
    expect(combined[0]?.visibleModels).toEqual(["gpt-5"]);
    expect(filterModelSwitcherGroups(profiles, "空网关").map((g) => g.profile.id)).toEqual([
      "empty-gw",
    ]);
    expect(filterModelSwitcherGroups(profiles, "no-such-model")).toEqual([]);
  });

  it("左侧服务商搜索与右侧单服务商模型搜索彼此独立且支持多词 AND", () => {
    expect(filterProviderProfiles(profiles, "").map((p) => p.id)).toEqual([
      "self-relay",
      "openai-main",
      "empty-gw",
    ]);
    expect(filterProviderProfiles(profiles, "anthropic").map((p) => p.id)).toEqual(["self-relay"]);
    expect(filterProviderProfiles(profiles, "openai responses").map((p) => p.id)).toEqual([
      "openai-main",
    ]);
    expect(filterProviderProfiles(profiles, "不存在的服务商")).toEqual([]);

    const relayModels = profileAvailableModels(profiles[0] as ProviderProfileDto);
    expect(filterProfileModels(relayModels, "claude 4-6")).toEqual(["claude-opus-4-6"]);
    expect(filterProfileModels(relayModels, "o4-mini")).toEqual([]);
  });

  it("收藏与最近使用引用解析自动过滤悬空服务商与下线模型、保序去重，并支持在标签内联合筛选", () => {
    const resolved = resolveModelEntries(profiles, [
      { profileId: "openai-main", model: "gpt-5" },
      { profileId: "deleted-prof", model: "gpt-5" },
      { profileId: "self-relay", model: "removed-model" },
      { profileId: "self-relay", model: "claude-opus-4-6" },
      { profileId: "openai-main", model: "gpt-5" },
    ]);
    expect(resolved.map((e) => [e.profile.id, e.model])).toEqual([
      ["openai-main", "gpt-5"],
      ["self-relay", "claude-opus-4-6"],
    ]);

    expect(filterResolvedModelEntries(resolved, "官方").map((e) => e.model)).toEqual(["gpt-5"]);
    expect(filterResolvedModelEntries(resolved, "自用 opus").map((e) => e.model)).toEqual([
      "claude-opus-4-6",
    ]);
    expect(filterResolvedModelEntries(resolved, "deepseek")).toEqual([]);
  });

  it("splitModelNameParts 拆解命名空间与日期/标签后缀且拼接后保持原模型名逐字一致", () => {
    const samples = [
      "claude-sonnet-4-5",
      "claude-3-5-sonnet-20241022",
      "anthropic/claude-sonnet-4-5",
      "deepseek/deepseek-r1:free",
      "openai/gpt-4o-20241120",
    ];
    for (const model of samples) {
      const parts = splitModelNameParts(model);
      expect(`${parts.namespace}${parts.primary}${parts.suffix}`).toBe(model);
    }
    expect(splitModelNameParts("claude-3-5-sonnet-20241022")).toEqual({
      namespace: "",
      primary: "claude-3-5-sonnet",
      suffix: "-20241022",
    });
    expect(splitModelNameParts("deepseek/deepseek-r1:free")).toEqual({
      namespace: "deepseek/",
      primary: "deepseek-r1",
      suffix: ":free",
    });
  });

  it("全局、单服务商与收藏检索均支持按 resolvedModels.displayName 匹配", () => {
    const withDisplayNames: ProviderProfileDto[] = [
      makeProfile({
        id: "ant-main",
        name: "Anthropic 官方",
        preset: "anthropic",
        protocol: "anthropic_messages",
        syncedModels: ["claude-sonnet-4-5", "claude-haiku-3-5"],
        resolvedModels: {
          "claude-sonnet-4-5": {
            displayName: "主力编码模型",
            contextWindow: 1_000_000,
            contextWindowSource: "override",
          },
          "claude-haiku-3-5": {
            displayName: "Claude Haiku 3.5",
            contextWindow: 200_000,
            contextWindowSource: "catalog",
          },
        },
      }),
    ];

    expect(filterModelSwitcherGroups(withDisplayNames, "主力")[0]?.visibleModels).toEqual([
      "claude-sonnet-4-5",
    ]);
    expect(
      filterProfileModels(
        profileAvailableModels(withDisplayNames[0] as ProviderProfileDto),
        "主力",
        withDisplayNames[0]?.resolvedModels,
      ),
    ).toEqual(["claude-sonnet-4-5"]);

    const favEntries = resolveModelEntries(withDisplayNames, [
      { profileId: "ant-main", model: "claude-sonnet-4-5" },
      { profileId: "ant-main", model: "claude-haiku-3-5" },
    ]);
    expect(filterResolvedModelEntries(favEntries, "主力").map((e) => e.model)).toEqual([
      "claude-sonnet-4-5",
    ]);
  });
});
