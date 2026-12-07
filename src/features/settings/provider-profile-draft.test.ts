import { describe, expect, it } from "vitest";

import type { ProviderProfileDto } from "@/types/ipc-provider";

import {
  addManualModelToDraft,
  applyProtocolChangeToDraft,
  applySyncedModelsToDraft,
  buildSaveProfilePayload,
  buildSyncModelsPayload,
  combineModels,
  createDraftFromProfile,
  createNewDraft,
  formatProfileSummary,
  generateProfileId,
  parseMaxOutputTokensInput,
  removeModelFromDraft,
} from "./provider-profile-draft";

const samplePresetProfile: ProviderProfileDto = {
  id: "ant-main",
  name: "Anthropic 官方",
  preset: "anthropic",
  protocol: "anthropic_messages",
  baseUrl: "https://api.anthropic.com",
  maxOutputTokens: 8192,
  syncedModels: ["claude-sonnet-4-5", "claude-haiku-3-5"],
  customModels: ["claude-haiku-3-5", "claude-custom"],
  reasoningEfforts: {},
  supportedReasoningEfforts: ["low", "medium", "high"],
  supportsModelListing: true,
  apiKeyConfigured: true,
};

const sampleCustomChatProfile: ProviderProfileDto = {
  id: "chat-gw",
  name: "自建 OpenAI Chat",
  preset: "custom",
  protocol: "openai_chat_completions",
  baseUrl: "https://gateway.internal.example",
  custom: {
    protocol: "openai_chat_completions",
    baseUrl: "https://gateway.internal.example",
    includeUsage: false,
  },
  maxOutputTokens: null,
  syncedModels: ["deepseek-chat"],
  customModels: [],
  reasoningEfforts: {},
  supportedReasoningEfforts: ["none", "low", "medium", "high"],
  supportsModelListing: true,
  apiKeyConfigured: true,
};

describe("provider-profile-draft 纯函数", () => {
  it("parseMaxOutputTokensInput 校验空值、上下界与非法输入", () => {
    expect(parseMaxOutputTokensInput("  ")).toEqual({ ok: true, value: null });
    expect(parseMaxOutputTokensInput("1")).toEqual({ ok: true, value: 1 });
    expect(parseMaxOutputTokensInput("1000000")).toEqual({ ok: true, value: 1_000_000 });
    for (const bad of ["0", "1000001", "-5", "12.5", "abc"]) {
      expect(parseMaxOutputTokensInput(bad).ok).toBe(false);
    }
  });

  it("generateProfileId 按协议前缀跳过冲突编号", () => {
    expect(generateProfileId("anthropic_messages", ["anthropic-1", "anthropic-2"])).toBe(
      "anthropic-3",
    );
    expect(generateProfileId("openai_chat_completions", [])).toBe("openai-chat-1");
    expect(generateProfileId("openai_responses", ["openai-responses-1"])).toBe(
      "openai-responses-2",
    );
  });

  it("combineModels 去重并保留 synced 与 custom 双来源标记", () => {
    expect(combineModels(["m1", "m2"], ["m2", "m3"])).toEqual([
      { id: "m1", synced: true, custom: false },
      { id: "m2", synced: true, custom: true },
      { id: "m3", synced: false, custom: true },
    ]);
  });

  it("新建草稿固定 preset=custom 且 Base URL 初始为空；切协议不自动填充域名，编辑预设不可改协议", () => {
    const fresh = createNewDraft([]);
    expect(fresh.preset).toBe("custom");
    expect(fresh.baseUrl).toBe("");

    const switched = applyProtocolChangeToDraft(fresh, "openai_responses");
    expect(switched.protocol).toBe("openai_responses");
    expect(switched.baseUrl).toBe("");

    const customUrlNew = { ...fresh, baseUrl: "https://gateway.internal.example" };
    const switchedCustom = applyProtocolChangeToDraft(customUrlNew, "openai_chat_completions");
    expect(switchedCustom.protocol).toBe("openai_chat_completions");
    expect(switchedCustom.baseUrl).toBe("https://gateway.internal.example");

    const editingPreset = createDraftFromProfile(
      samplePresetProfile,
      "ant-main",
      "claude-sonnet-4-5",
    );
    expect(editingPreset.preset).toBe("anthropic");
    expect(applyProtocolChangeToDraft(editingPreset, "openai_responses")).toBe(editingPreset);
  });

  it("手动增删与同步模型严格保留自定义模型并维护 preferredModel 回退", () => {
    let draft = createNewDraft([]);
    draft = addManualModelToDraft(draft, " custom-a ");
    expect(draft.customModels).toEqual(["custom-a"]);
    expect(draft.preferredModel).toBe("custom-a");

    // 重复添加幂等返回原引用
    expect(addManualModelToDraft(draft, "custom-a")).toBe(draft);

    // 同步不覆盖 customModels，且保留现有 preferredModel
    draft = applySyncedModelsToDraft(draft, ["gpt-5", "gpt-5-mini"]);
    expect(draft.syncedModels).toEqual(["gpt-5", "gpt-5-mini"]);
    expect(draft.customModels).toEqual(["custom-a"]);
    expect(draft.preferredModel).toBe("custom-a");

    // 移除 preferredModel 后回退至首个可用模型
    draft = removeModelFromDraft(draft, "custom-a");
    expect(draft.preferredModel).toBe("gpt-5");
  });

  it("buildSaveProfilePayload 与 buildSyncModelsPayload 按预设/自定义输出合规载荷且不含已删字段", () => {
    const presetDraft = {
      ...createDraftFromProfile(samplePresetProfile, "ant-main", "claude-sonnet-4-5"),
      apiKeyInput: "sk-ant-temp",
    };

    const presetPayload = buildSaveProfilePayload(presetDraft, {
      activate: true,
      maxOutputTokens: 16384,
    });
    expect(presetPayload.preset).toBe("anthropic");
    expect(presetPayload.custom).toBeUndefined();
    expect(presetPayload.maxOutputTokens).toBe(16384);
    expect(presetPayload.apiKey).toBe("sk-ant-temp");
    expect(presetPayload.clearApiKey).toBeUndefined();

    const cleared = buildSaveProfilePayload(presetDraft, { clearApiKey: true });
    expect(cleared.clearApiKey).toBe(true);
    expect(cleared.apiKey).toBeUndefined();

    expect(buildSyncModelsPayload(presetDraft)).toEqual({
      profileId: "ant-main",
      preset: "anthropic",
      apiKey: "sk-ant-temp",
    });

    const customChatDraft = createDraftFromProfile(
      sampleCustomChatProfile,
      "chat-gw",
      "deepseek-chat",
    );
    const customChatPayload = buildSaveProfilePayload(customChatDraft, { activate: false });
    expect(customChatPayload.preset).toBe("custom");
    expect(customChatPayload.custom).toEqual({
      protocol: "openai_chat_completions",
      baseUrl: "https://gateway.internal.example",
      includeUsage: false,
    });
    expect(customChatPayload.maxOutputTokens).toBeUndefined();

    expect(buildSyncModelsPayload(customChatDraft)).toEqual({
      profileId: "chat-gw",
      preset: "custom",
      custom: {
        protocol: "openai_chat_completions",
        baseUrl: "https://gateway.internal.example",
        includeUsage: false,
      },
    });
  });

  it("formatProfileSummary 合并去重模型总数与激活态前缀", () => {
    expect(formatProfileSummary(samplePresetProfile, "ant-main", "claude-sonnet-4-5")).toBe(
      "当前：claude-sonnet-4-5 · Anthropic · https://api.anthropic.com · 已存密钥 · 3 个模型",
    );
    expect(formatProfileSummary(samplePresetProfile, "other", null)).toBe(
      "Anthropic · https://api.anthropic.com · 已存密钥 · 3 个模型",
    );
  });
});
