// @vitest-environment node
import { describe, expect, it } from "vitest";

import type { ProviderProfileDto } from "@/types/ipc-provider";

import type { ModelProbeState } from "./model-probe-state";
import {
  ALL_PROVIDERS_FILTER,
  buildBatchTargets,
  buildTestableModelEntries,
  filterTestableModelEntries,
  makeModelProbeKey,
  pruneSelectedKeys,
  resolveSelectionSummary,
  summarizeProbeStates,
  toggleSelectAllFiltered,
} from "./model-test-helpers";
import { findDuplicateModelNames, resolveProviderDisplayLabels } from "./provider-model-labels";

const SAMPLE_PROFILES: ProviderProfileDto[] = [
  {
    id: "ant-main",
    name: "Anthropic 官方",
    preset: "anthropic",
    protocol: "anthropic_messages",
    baseUrl: "https://api.anthropic.com",
    maxOutputTokens: null,
    syncedModels: ["claude-sonnet-4-5", "claude-opus-4-6"],
    customModels: ["claude-custom-lab"],
    supportsModelListing: true,
    apiKeyConfigured: true,
    modelOverrides: {},
  resolvedModels: {},
  },
  {
    id: "relay-1",
    name: "自用网关",
    preset: "custom",
    protocol: "openai_chat_completions",
    baseUrl: "https://relay.example.com",
    custom: {
      protocol: "openai_chat_completions",
      baseUrl: "https://relay.example.com",
    },
    maxOutputTokens: null,
    syncedModels: ["claude-sonnet-4-5", "deepseek-chat"],
    customModels: [],
    supportsModelListing: true,
    apiKeyConfigured: false,
    modelOverrides: {},
  resolvedModels: {},
  },
];

describe("model-test-helpers 纯逻辑（列表构建、筛选、多选、裁剪与结果汇总）", () => {
  it("跨服务商构建唯一 key，保留同名模型在不同服务商下的独立身份", () => {
    const entries = buildTestableModelEntries(SAMPLE_PROFILES);
    expect(entries.map((e) => e.key)).toEqual([
      "ant-main::claude-sonnet-4-5",
      "ant-main::claude-opus-4-6",
      "ant-main::claude-custom-lab",
      "relay-1::claude-sonnet-4-5",
      "relay-1::deepseek-chat",
    ]);
    expect(entries[2]).toMatchObject({ synced: false, custom: true });
    expect(entries[0]).toMatchObject({ synced: true, custom: false });
  });

  it("支持按服务商筛选与多词关键词搜索（匹配模型 ID、服务商名与预设）", () => {
    const entries = buildTestableModelEntries(SAMPLE_PROFILES);

    expect(filterTestableModelEntries(entries, ALL_PROVIDERS_FILTER, "")).toHaveLength(5);
    expect(
      filterTestableModelEntries(entries, "relay-1", "").map((e) => e.model),
    ).toEqual(["claude-sonnet-4-5", "deepseek-chat"]);

    // 多词 AND 匹配跨模型与服务商名。
    expect(
      filterTestableModelEntries(entries, ALL_PROVIDERS_FILTER, "自用 claude").map((e) => e.key),
    ).toEqual(["relay-1::claude-sonnet-4-5"]);

    expect(
      filterTestableModelEntries(entries, "ant-main", "OPUS").map((e) => e.model),
    ).toEqual(["claude-opus-4-6"]);
  });

  it("全选当前筛选子集时保留筛选外已勾选模型，取消全选仅撤销当前子集", () => {
    const entries = buildTestableModelEntries(SAMPLE_PROFILES);
    const initial = new Set([makeModelProbeKey("relay-1", "deepseek-chat")]);
    const antOnly = filterTestableModelEntries(entries, "ant-main", "");

    // 初始在 ant-main 子集内未选任何项。
    expect(resolveSelectionSummary(antOnly, initial)).toEqual({
      filteredSelectedCount: 0,
      allFilteredSelected: false,
      someFilteredSelected: false,
    });

    // 全选 ant-main 子集，relay-1::deepseek-chat 仍保留。
    const afterSelectAll = toggleSelectAllFiltered(initial, antOnly);
    expect(afterSelectAll.size).toBe(4);
    expect(afterSelectAll.has("relay-1::deepseek-chat")).toBe(true);
    expect(resolveSelectionSummary(antOnly, afterSelectAll)).toEqual({
      filteredSelectedCount: 3,
      allFilteredSelected: true,
      someFilteredSelected: false,
    });

    // 取消其中一个进入半选态。
    const partial = new Set(afterSelectAll);
    partial.delete("ant-main::claude-opus-4-6");
    expect(resolveSelectionSummary(antOnly, partial)).toEqual({
      filteredSelectedCount: 2,
      allFilteredSelected: false,
      someFilteredSelected: true,
    });

    // 在全选状态下再次点击全选，仅移除当前筛选子集。
    const afterDeselectAll = toggleSelectAllFiltered(afterSelectAll, antOnly);
    expect([...afterDeselectAll]).toEqual(["relay-1::deepseek-chat"]);
  });

  it("服务商或模型移除后自动裁剪失效勾选键，并按列表顺序组装批量目标与汇总状态", () => {
    const entries = buildTestableModelEntries(SAMPLE_PROFILES);
    const pruned = pruneSelectedKeys(
      new Set(["ant-main::claude-opus-4-6", "deleted::ghost-model", "relay-1::deepseek-chat"]),
      entries,
    );
    expect(buildBatchTargets(pruned, entries).map((e) => e.key)).toEqual([
      "ant-main::claude-opus-4-6",
      "relay-1::deepseek-chat",
    ]);

    const probes: Record<string, ModelProbeState> = {
      "ant-main::claude-sonnet-4-5": { status: "ok", latencyMs: 120 },
      "ant-main::claude-opus-4-6": { status: "error", message: "HTTP 404" },
      "relay-1::claude-sonnet-4-5": { status: "testing" },
      "relay-1::deepseek-chat": { status: "queued" },
    };
    const summary = summarizeProbeStates(entries, probes);
    expect(summary.ok).toBe(1);
    expect(summary.error).toBe(1);
    expect(summary.testing).toBe(1);
    expect(summary.queued).toBe(1);
    expect(summary.inFlight).toBe(2);
    expect(summary.completed).toBe(2);
    expect(summary.failedEntries.map((e) => e.key)).toEqual(["ant-main::claude-opus-4-6"]);
  });

  it("识别跨服务商同名模型，并对同名服务商按主机名或配置 ID 自动区分展示名", () => {
    const entries = buildTestableModelEntries(SAMPLE_PROFILES);
    expect([...findDuplicateModelNames(entries)]).toEqual(["claude-sonnet-4-5"]);

    const uniqueLabels = resolveProviderDisplayLabels(SAMPLE_PROFILES);
    expect(uniqueLabels.get("ant-main")).toBe("Anthropic 官方");
    expect(uniqueLabels.get("relay-1")).toBe("自用网关");

    const baseRelay = SAMPLE_PROFILES[1];
    expect(baseRelay).toBeDefined();
    if (!baseRelay) return;

    const sameNameDifferentHosts: ProviderProfileDto[] = [
      { ...baseRelay, id: "gw-a", name: "自用网关", baseUrl: "https://a.example.com" },
      { ...baseRelay, id: "gw-b", name: "自用网关", baseUrl: "https://b.example.com" },
    ];
    const hostLabels = resolveProviderDisplayLabels(sameNameDifferentHosts);
    expect(hostLabels.get("gw-a")).toBe("自用网关 · a.example.com");
    expect(hostLabels.get("gw-b")).toBe("自用网关 · b.example.com");
    // 同名服务商展示主机名后，按主机名搜索可精准命中对应条目。
    const hostEntries = buildTestableModelEntries(sameNameDifferentHosts);
    expect(
      filterTestableModelEntries(hostEntries, ALL_PROVIDERS_FILTER, "a.example.com").map(
        (e) => e.key,
      ),
    ).toEqual(["gw-a::claude-sonnet-4-5", "gw-a::deepseek-chat"]);

    const sameNameSameHost: ProviderProfileDto[] = [
      { ...baseRelay, id: "gw-a", name: "自用网关", baseUrl: "https://same.example.com" },
      { ...baseRelay, id: "gw-b", name: "自用网关", baseUrl: "https://same.example.com" },
    ];
    const idLabels = resolveProviderDisplayLabels(sameNameSameHost);
    expect(idLabels.get("gw-a")).toBe("自用网关 · gw-a");
    expect(idLabels.get("gw-b")).toBe("自用网关 · gw-b");
  });
});
