import { describe, expect, it } from "vitest";

import type { ProviderProfileDto } from "@/types/ipc-provider";

import {
  addManualModelToDraft,
  applyProtocolChangeToDraft,
  applySyncedModelsToDraft,
  buildSaveProfilePayload,
  combineModels,
  createDraftFromProfile,
  createNewDraft,
  formatProfileSummary,
  generateProfileId,
  parseMaxOutputTokensInput,
  removeModelFromDraft,
} from "./provider-profile-draft";

const sampleProfile: ProviderProfileDto = {
  id: "ant-main",
  name: "Anthropic 官方",
  protocol: "anthropic_messages",
  baseUrl: "https://api.anthropic.com",
  anthropic: { authMode: "api_key", maxOutputTokens: 8192 },
  syncedModels: ["claude-sonnet-4-5", "claude-haiku-3-5"],
  customModels: ["claude-haiku-3-5", "claude-custom"],
  reasoningEfforts: {},
  supportedReasoningEfforts: ["low", "medium", "high"],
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

  it("applyProtocolChangeToDraft 仅在新建且为默认地址时切换默认 Base URL", () => {
    const fresh = createNewDraft([]);
    const switched = applyProtocolChangeToDraft(fresh, "openai_responses");
    expect(switched.baseUrl).toBe("https://api.openai.com");

    const customUrlNew = { ...fresh, baseUrl: "https://gateway.internal.example" };
    expect(applyProtocolChangeToDraft(customUrlNew, "openai_chat_completions").baseUrl).toBe(
      "https://gateway.internal.example",
    );

    const editing = createDraftFromProfile(sampleProfile, "ant-main", "claude-sonnet-4-5");
    expect(applyProtocolChangeToDraft(editing, "openai_responses").baseUrl).toBe(
      "https://api.anthropic.com",
    );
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

  it("buildSaveProfilePayload 按协议裁剪专属字段并确保 clearApiKey 不携带明文密钥", () => {
    const draft = {
      ...createDraftFromProfile(sampleProfile, "ant-main", "claude-sonnet-4-5"),
      apiKeyInput: "sk-ant-temp",
    };

    const normal = buildSaveProfilePayload(draft, { activate: true, maxOutputTokens: 16384 });
    expect(normal.anthropic).toEqual({ authMode: "api_key", maxOutputTokens: 16384 });
    expect(normal.openaiChat).toBeUndefined();
    expect(normal.apiKey).toBe("sk-ant-temp");
    expect(normal.clearApiKey).toBeUndefined();

    const cleared = buildSaveProfilePayload(draft, { clearApiKey: true });
    expect(cleared.clearApiKey).toBe(true);
    expect(cleared.apiKey).toBeUndefined();
  });

  it("formatProfileSummary 合并去重模型总数与激活态前缀", () => {
    expect(formatProfileSummary(sampleProfile, "ant-main", "claude-sonnet-4-5")).toBe(
      "当前：claude-sonnet-4-5 · Anthropic · https://api.anthropic.com · 已存密钥 · 3 个模型",
    );
    expect(formatProfileSummary(sampleProfile, "other", null)).toBe(
      "Anthropic · https://api.anthropic.com · 已存密钥 · 3 个模型",
    );
  });
});
