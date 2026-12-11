// @vitest-environment node
import { describe, expect, it } from "vitest";

import {
  formatContextWindowCompact,
} from "@/shared/model-metadata";
import { combineModels } from "@/shared/provider-models";
import type { ProviderPresetDto, ProviderProfileDto } from "@/types/ipc-provider";

import {
  collectValidModelOverrides,
  EMPTY_MODEL_OVERRIDE_INPUT,
  parseModelContextWindowInput,
  parseModelDisplayNameInput,
  parseModelMaxOutputTokensInput,
  parseModelPriceInput,
  resolveEffectiveModelMeta,
} from "./model-overrides-draft";
import {
  addManualModelToDraft,
  applyPresetChangeToDraft,
  applyProtocolChangeToDraft,
  applySyncedModelsToDraft,
  buildSaveProfilePayload,
  buildSyncModelsPayload,
  buildTestModelPayloadFromDraft,
  buildTestModelPayloadFromProfile,
  createDraftFromProfile,
  createNewDraft,
  formatCustomHost,
  generatePresetDefaultName,
  generateProfileId,
  getAdvancedFieldsVisibility,
  hasCustomOriginChanged,
  parseMaxOutputTokensInput,
  removeModelFromDraft,
  setModelOverrideInput,
  shouldAutoRefreshAfterSave,
  validateDraftModelOverrides,
} from "./provider-profile-draft";

const TEST_PRESETS: ProviderPresetDto[] = [
  { id: "anthropic", name: "Anthropic", protocol: "anthropic_messages", baseUrl: "https://api.anthropic.com", supportsModelListing: true, defaultModels: [] },
  { id: "openai", name: "OpenAI", protocol: "openai_responses", baseUrl: "https://api.openai.com", supportsModelListing: true, defaultModels: [] },
  { id: "deepseek", name: "DeepSeek", protocol: "openai_chat_completions", baseUrl: "https://api.deepseek.com", supportsModelListing: true, defaultModels: [] },
  { id: "openrouter", name: "OpenRouter", protocol: "openai_chat_completions", baseUrl: "https://openrouter.ai/api", supportsModelListing: true, defaultModels: [] },
  { id: "moonshot", name: "Moonshot（Kimi）", protocol: "openai_chat_completions", baseUrl: "https://api.moonshot.cn", supportsModelListing: true, defaultModels: [] },
  { id: "zhipu", name: "智谱", protocol: "openai_chat_completions", baseUrl: "https://open.bigmodel.cn/api/paas", supportsModelListing: false, defaultModels: ["glm-5.4"] },
  { id: "dashscope", name: "通义（DashScope）", protocol: "openai_chat_completions", baseUrl: "https://dashscope.aliyuncs.com/compatible-mode", supportsModelListing: false, defaultModels: ["qwen4-max", "qwen3.7-plus", "qwen3.8-flash"] },
];

const samplePresetProfile: ProviderProfileDto = {
  id: "ant-main",
  name: "Anthropic 官方",
  preset: "anthropic",
  protocol: "anthropic_messages",
  baseUrl: "https://api.anthropic.com",
  maxOutputTokens: 8192,
  syncedModels: ["claude-sonnet-4-5", "claude-haiku-3-5"],
  customModels: ["claude-haiku-3-5", "claude-custom"],
  supportsModelListing: true,
  apiKeyConfigured: true,
  modelOverrides: {},
  resolvedModels: {},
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
  supportsModelListing: true,
  apiKeyConfigured: true,
  modelOverrides: {},
  resolvedModels: {},
};

const sampleUnkeyedCustomProfile: ProviderProfileDto = {
  ...sampleCustomChatProfile,
  id: "chat-gw-nokey",
  name: "未配密钥自定义网关",
  custom: {
    protocol: "openai_chat_completions",
    baseUrl: "https://gateway.internal.example",
  },
  apiKeyConfigured: false,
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

  it("generateProfileId 按预设或协议前缀跳过冲突编号", () => {
    expect(generateProfileId("anthropic_messages", ["anthropic-1", "anthropic-2"])).toBe(
      "anthropic-3",
    );
    expect(generateProfileId("openai_chat_completions", [])).toBe("openai-chat-1");
    expect(generateProfileId("openai_responses", ["openai-responses-1"])).toBe(
      "openai-responses-2",
    );
    expect(generateProfileId("deepseek", ["deepseek-1"])).toBe("deepseek-2");
    expect(generateProfileId("custom", [])).toBe("custom-1");
  });

  it("generatePresetDefaultName 无重名取展示名，重名依次递增 2/3 后缀", () => {
    expect(generatePresetDefaultName("Anthropic", [])).toBe("Anthropic");
    expect(generatePresetDefaultName("Anthropic", ["Anthropic"])).toBe("Anthropic 2");
    expect(generatePresetDefaultName("Anthropic", ["Anthropic", "Anthropic 2", "DeepSeek"])).toBe(
      "Anthropic 3",
    );
    expect(generatePresetDefaultName("智谱", [" 智谱 ", "智谱 3"])).toBe("智谱 2");
  });

  it("combineModels 去重并保留 synced 与 custom 双来源标记", () => {
    expect(combineModels(["m1", "m2"], ["m2", "m3"])).toEqual([
      { id: "m1", synced: true, custom: false },
      { id: "m2", synced: true, custom: true },
      { id: "m3", synced: false, custom: true },
    ]);
  });

  it("createNewDraft 默认选中首个预设并去重命名，无预设时回退自定义", () => {
    const first = createNewDraft(TEST_PRESETS, ["anthropic"], ["Anthropic"]);
    expect(first.isNew).toBe(true);
    expect(first.preset).toBe("anthropic");
    expect(first.name).toBe("Anthropic 2");
    expect(first.protocol).toBe("anthropic_messages");
    expect(first.supportsModelListing).toBe(true);
    expect(first.customModels).toEqual([]);
    expect(first.preferredModel).toBeNull();

    const fallbackCustom = createNewDraft([], [], []);
    expect(fallbackCustom.preset).toBe("custom");
    expect(fallbackCustom.name).toBe("");
    expect(fallbackCustom.baseUrl).toBe("");
    expect(fallbackCustom.supportsModelListing).toBe(true);
  });

  it("切换服务商时重置模型与预填 defaultModels、按手改状态处理名称并保留密钥，编辑态禁止切换", () => {
    let draft = createNewDraft(TEST_PRESETS, ["anthropic"], ["Anthropic"]);
    draft = {
      ...draft,
      apiKeyInput: "sk-temp-keep",
      syncedModels: ["claude-sonnet-4-5"],
      customModels: ["manual-old"],
      preferredModel: "claude-sonnet-4-5",
    };

    // 未手改名称，切到智谱（supportsModelListing: false）-> 预填默认模型、更新名称、保留密钥。
    draft = applyPresetChangeToDraft(draft, "zhipu", TEST_PRESETS, ["anthropic"], ["Anthropic"]);
    expect(draft.preset).toBe("zhipu");
    expect(draft.name).toBe("智谱");
    expect(draft.supportsModelListing).toBe(false);
    expect(draft.syncedModels).toEqual([]);
    expect(draft.customModels).toEqual(["glm-5.4"]);
    expect(draft.preferredModel).toBe("glm-5.4");
    expect(draft.apiKeyInput).toBe("sk-temp-keep");

    // 切到通义 -> 替换 defaultModels 且首选首个模型。
    draft = applyPresetChangeToDraft(
      draft,
      "dashscope",
      TEST_PRESETS,
      ["anthropic"],
      ["Anthropic"],
    );
    expect(draft.preset).toBe("dashscope");
    expect(draft.name).toBe("通义（DashScope）");
    expect(draft.customModels).toEqual(["qwen4-max", "qwen3.7-plus", "qwen3.8-flash"]);
    expect(draft.preferredModel).toBe("qwen4-max");
    expect(draft.apiKeyInput).toBe("sk-temp-keep");

    // 切到自定义 -> 名称预填为空、Base URL 为空、模型清空、密钥保留。
    draft = applyPresetChangeToDraft(draft, "custom", TEST_PRESETS, ["anthropic"], ["Anthropic"]);
    expect(draft.preset).toBe("custom");
    expect(draft.name).toBe("");
    expect(draft.baseUrl).toBe("");
    expect(draft.supportsModelListing).toBe(true);
    expect(draft.customModels).toEqual([]);
    expect(draft.preferredModel).toBeNull();
    expect(draft.apiKeyInput).toBe("sk-temp-keep");

    // 用户手改名称后切回 DeepSeek -> 保留手改名称与密钥。
    draft = { ...draft, name: "我的深度求索" };
    draft = applyPresetChangeToDraft(
      draft,
      "deepseek",
      TEST_PRESETS,
      ["anthropic"],
      ["Anthropic"],
    );
    expect(draft.preset).toBe("deepseek");
    expect(draft.name).toBe("我的深度求索");
    expect(draft.apiKeyInput).toBe("sk-temp-keep");

    // 编辑已保存配置禁止切换服务商与预设协议。
    const editingPreset = createDraftFromProfile(
      samplePresetProfile,
      "ant-main",
      "claude-sonnet-4-5",
    );
    expect(
      applyPresetChangeToDraft(editingPreset, "deepseek", TEST_PRESETS, ["ant-main"], []),
    ).toBe(editingPreset);
    expect(applyProtocolChangeToDraft(editingPreset, "openai_responses")).toBe(editingPreset);
  });

  it("自定义草稿切协议不填充官方域名并保留已填自定义地址", () => {
    const fresh = applyPresetChangeToDraft(
      createNewDraft(TEST_PRESETS, [], []),
      "custom",
      TEST_PRESETS,
      [],
      [],
    );
    const switched = applyProtocolChangeToDraft(fresh, "openai_responses");
    expect(switched.protocol).toBe("openai_responses");
    expect(switched.baseUrl).toBe("");

    const customUrlNew = { ...fresh, baseUrl: "https://gateway.internal.example" };
    const switchedCustom = applyProtocolChangeToDraft(customUrlNew, "openai_chat_completions");
    expect(switchedCustom.protocol).toBe("openai_chat_completions");
    expect(switchedCustom.baseUrl).toBe("https://gateway.internal.example");
  });

  it("getAdvancedFieldsVisibility 按配置类型返回精确的高级项可见性", () => {
    expect(getAdvancedFieldsVisibility("anthropic", "anthropic_messages")).toEqual({
      showAuthMode: false,
      showMaxOutputTokens: true,
      showIncludeUsage: false,
      hasAny: true,
    });
    expect(getAdvancedFieldsVisibility("custom", "anthropic_messages")).toEqual({
      showAuthMode: true,
      showMaxOutputTokens: true,
      showIncludeUsage: false,
      hasAny: true,
    });
    expect(getAdvancedFieldsVisibility("custom", "openai_chat_completions")).toEqual({
      showAuthMode: false,
      showMaxOutputTokens: false,
      showIncludeUsage: true,
      hasAny: true,
    });
    for (const [preset, protocol] of [
      ["openai", "openai_responses"],
      ["deepseek", "openai_chat_completions"],
      ["openrouter", "openai_chat_completions"],
      ["moonshot", "openai_chat_completions"],
      ["zhipu", "openai_chat_completions"],
      ["dashscope", "openai_chat_completions"],
      ["custom", "openai_responses"],
    ] as const) {
      expect(getAdvancedFieldsVisibility(preset, protocol).hasAny).toBe(false);
    }
  });

  it("手动增删与同步模型严格保留自定义模型并维护 preferredModel 回退", () => {
    let draft = createNewDraft(TEST_PRESETS, [], []);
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

  it("hasCustomOriginChanged 正确归一化 scheme/host/port，忽略路径变化与非法 URL", () => {
    expect(
      hasCustomOriginChanged(
        "https://gateway.internal.example",
        "https://GATEWAY.INTERNAL.EXAMPLE:443/v2",
      ),
    ).toBe(false);
    expect(hasCustomOriginChanged("http://localhost:80/a", "http://localhost/b")).toBe(false);
    expect(
      hasCustomOriginChanged("https://gateway.internal.example", "http://gateway.internal.example"),
    ).toBe(true);
    expect(
      hasCustomOriginChanged("https://gateway.internal.example", "https://other.internal.example"),
    ).toBe(true);
    expect(
      hasCustomOriginChanged(
        "https://gateway.internal.example",
        "https://gateway.internal.example:8443",
      ),
    ).toBe(true);
    // 非法 URL 交由后端 validate_base_url 报错，不误判为改源
    expect(hasCustomOriginChanged("https://gateway.internal.example", "file:///etc/passwd")).toBe(
      false,
    );
    expect(hasCustomOriginChanged("https://gateway.internal.example", "not-a-url")).toBe(false);
  });

  it("buildSaveProfilePayload 与 buildSyncModelsPayload 按规则输出载荷（开启用量省 includeUsage、无密钥改源自动 clearApiKey）", () => {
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

    // 自定义 OpenAI Chat 关闭用量传 includeUsage: false；开启时不传 includeUsage。
    const customChatOffDraft = createDraftFromProfile(
      sampleCustomChatProfile,
      "chat-gw",
      "deepseek-chat",
    );
    const customChatOffPayload = buildSaveProfilePayload(customChatOffDraft, { activate: false });
    expect(customChatOffPayload.preset).toBe("custom");
    expect(customChatOffPayload.custom).toEqual({
      protocol: "openai_chat_completions",
      baseUrl: "https://gateway.internal.example",
      includeUsage: false,
    });
    expect(customChatOffPayload.maxOutputTokens).toBeUndefined();

    expect(buildSyncModelsPayload(customChatOffDraft)).toEqual({
      profileId: "chat-gw",
      preset: "custom",
      custom: {
        protocol: "openai_chat_completions",
        baseUrl: "https://gateway.internal.example",
        includeUsage: false,
      },
    });

    const customChatOnDraft = { ...customChatOffDraft, includeUsage: true };
    const customChatOnPayload = buildSaveProfilePayload(customChatOnDraft, { activate: false });
    expect(customChatOnPayload.custom).toEqual({
      protocol: "openai_chat_completions",
      baseUrl: "https://gateway.internal.example",
    });
    expect("includeUsage" in (customChatOnPayload.custom ?? {})).toBe(false);

    // 编辑自定义配置且未存密钥，修改 Base URL 源且未填新密钥 -> 自动带 clearApiKey: true。
    const unkeyedMovedOriginDraft = {
      ...createDraftFromProfile(sampleUnkeyedCustomProfile, null, null),
      baseUrl: "https://other.internal.example",
    };
    const unkeyedMovedPayload = buildSaveProfilePayload(unkeyedMovedOriginDraft, {});
    expect(unkeyedMovedPayload.clearApiKey).toBe(true);
    expect(unkeyedMovedPayload.apiKey).toBeUndefined();

    // 同源改路径不自动带 clearApiKey。
    const unkeyedSameOriginDraft = {
      ...createDraftFromProfile(sampleUnkeyedCustomProfile, null, null),
      baseUrl: "https://gateway.internal.example/v2",
    };
    expect(buildSaveProfilePayload(unkeyedSameOriginDraft, {}).clearApiKey).toBeUndefined();

    // 未存密钥改源但填了新密钥 -> 带 apiKey 不带 clearApiKey。
    const unkeyedWithNewKeyPayload = buildSaveProfilePayload(
      { ...unkeyedMovedOriginDraft, apiKeyInput: "sk-new-host" },
      {},
    );
    expect(unkeyedWithNewKeyPayload.apiKey).toBe("sk-new-host");
    expect(unkeyedWithNewKeyPayload.clearApiKey).toBeUndefined();
  });

  it("shouldAutoRefreshAfterSave 覆盖新建、新密钥、改 Base URL、改接口类型、只改名、只改高级项与前置条件", () => {
    // 1. 新建配置（有密钥 + 支持列模型 -> true；无密钥或不支持列模型 -> false）
    const newDeepSeekDraft = {
      ...applyPresetChangeToDraft(
        createNewDraft(TEST_PRESETS, [], []),
        "deepseek",
        TEST_PRESETS,
        [],
        [],
      ),
      apiKeyInput: "sk-ds-1",
    };
    const newDeepSeekPayload = buildSaveProfilePayload(newDeepSeekDraft, { activate: true });
    const savedDeepSeek: ProviderProfileDto = {
      id: newDeepSeekDraft.id,
      name: newDeepSeekDraft.name,
      preset: "deepseek",
      protocol: "openai_chat_completions",
      baseUrl: "https://api.deepseek.com",
      maxOutputTokens: null,
      syncedModels: [],
      customModels: [],
      supportsModelListing: true,
      apiKeyConfigured: true,
      modelOverrides: {},
  resolvedModels: {},
    };
    expect(shouldAutoRefreshAfterSave(newDeepSeekDraft, newDeepSeekPayload, savedDeepSeek)).toBe(
      true,
    );
    expect(
      shouldAutoRefreshAfterSave(newDeepSeekDraft, newDeepSeekPayload, {
        ...savedDeepSeek,
        apiKeyConfigured: false,
      }),
    ).toBe(false);
    expect(
      shouldAutoRefreshAfterSave(newDeepSeekDraft, newDeepSeekPayload, {
        ...savedDeepSeek,
        supportsModelListing: false,
      }),
    ).toBe(false);

    // 2. 编辑已有配置：填新密钥 -> true
    const editKeyDraft = {
      ...createDraftFromProfile(samplePresetProfile, "ant-main", "claude-sonnet-4-5"),
      apiKeyInput: "sk-ant-rotated",
    };
    expect(
      shouldAutoRefreshAfterSave(
        editKeyDraft,
        buildSaveProfilePayload(editKeyDraft, {}),
        samplePresetProfile,
      ),
    ).toBe(true);

    // 3. 编辑自定义配置：改 Base URL（同源改路径） -> true；仅加尾斜杠 -> false
    const editUrlDraft = {
      ...createDraftFromProfile(sampleCustomChatProfile, "chat-gw", "deepseek-chat"),
      baseUrl: "https://gateway.internal.example/v2",
    };
    expect(
      shouldAutoRefreshAfterSave(
        editUrlDraft,
        buildSaveProfilePayload(editUrlDraft, {}),
        sampleCustomChatProfile,
      ),
    ).toBe(true);

    const trailingSlashOnlyDraft = {
      ...createDraftFromProfile(sampleCustomChatProfile, "chat-gw", "deepseek-chat"),
      baseUrl: "https://gateway.internal.example/",
    };
    expect(
      shouldAutoRefreshAfterSave(
        trailingSlashOnlyDraft,
        buildSaveProfilePayload(trailingSlashOnlyDraft, {}),
        sampleCustomChatProfile,
      ),
    ).toBe(false);

    // 4. 编辑自定义配置：改接口类型 -> true
    const editProtocolDraft = applyProtocolChangeToDraft(
      createDraftFromProfile(sampleCustomChatProfile, "chat-gw", "deepseek-chat"),
      "openai_responses",
    );
    expect(
      shouldAutoRefreshAfterSave(
        editProtocolDraft,
        buildSaveProfilePayload(editProtocolDraft, {}),
        { ...sampleCustomChatProfile, protocol: "openai_responses" },
      ),
    ).toBe(true);

    // 5. 只改名称 -> false
    const renameOnlyDraft = {
      ...createDraftFromProfile(samplePresetProfile, "ant-main", "claude-sonnet-4-5"),
      name: "Anthropic 改名",
    };
    expect(
      shouldAutoRefreshAfterSave(
        renameOnlyDraft,
        buildSaveProfilePayload(renameOnlyDraft, {}),
        samplePresetProfile,
      ),
    ).toBe(false);

    // 6. 只改高级项（maxOutputTokens / includeUsage） -> false
    const editAdvancedPresetDraft = {
      ...createDraftFromProfile(samplePresetProfile, "ant-main", "claude-sonnet-4-5"),
      maxOutputTokensInput: "16384",
    };
    expect(
      shouldAutoRefreshAfterSave(
        editAdvancedPresetDraft,
        buildSaveProfilePayload(editAdvancedPresetDraft, { maxOutputTokens: 16384 }),
        samplePresetProfile,
      ),
    ).toBe(false);

    const editAdvancedCustomDraft = {
      ...createDraftFromProfile(sampleCustomChatProfile, "chat-gw", "deepseek-chat"),
      includeUsage: true,
    };
    expect(
      shouldAutoRefreshAfterSave(
        editAdvancedCustomDraft,
        buildSaveProfilePayload(editAdvancedCustomDraft, {}),
        sampleCustomChatProfile,
      ),
    ).toBe(false);
  });

  it("createNewDraft 支持指定 preferredPreset，buildTestModelPayload 与 formatCustomHost 符合契约", () => {
    const zhipu = createNewDraft(TEST_PRESETS, [], [], "zhipu");
    expect(zhipu.preset).toBe("zhipu");
    expect(zhipu.name).toBe("智谱");
    expect(zhipu.supportsModelListing).toBe(false);
    expect(zhipu.customModels).toEqual(["glm-5.4"]);

    const customDraft = createNewDraft(TEST_PRESETS, [], [], "custom");
    expect(customDraft.preset).toBe("custom");
    expect(customDraft.name).toBe("");
    expect(customDraft.baseUrl).toBe("");

    // 新建草稿探测不带 profileId，携带输入密钥与 trim 后 model。
    expect(
      buildTestModelPayloadFromDraft({ ...zhipu, apiKeyInput: "sk-zhipu-test" }, " glm-5.4 "),
    ).toEqual({
      preset: "zhipu",
      apiKey: "sk-zhipu-test",
      model: "glm-5.4",
    });

    // 编辑自定义草稿探测携带 profileId、custom 与输入密钥。
    const editCustomDraft = {
      ...createDraftFromProfile(sampleCustomChatProfile, "chat-gw", "deepseek-chat"),
      apiKeyInput: "sk-custom-temp",
    };
    expect(buildTestModelPayloadFromDraft(editCustomDraft, "deepseek-chat")).toEqual({
      profileId: "chat-gw",
      preset: "custom",
      custom: {
        protocol: "openai_chat_completions",
        baseUrl: "https://gateway.internal.example",
        includeUsage: false,
      },
      apiKey: "sk-custom-temp",
      model: "deepseek-chat",
    });

    // 卡片已存配置探测携带 profileId（不带 apiKey），预设不带 custom，自定义带 custom。
    expect(buildTestModelPayloadFromProfile(samplePresetProfile, "claude-sonnet-4-5")).toEqual({
      profileId: "ant-main",
      preset: "anthropic",
      model: "claude-sonnet-4-5",
    });
    expect(buildTestModelPayloadFromProfile(sampleCustomChatProfile, "deepseek-chat")).toEqual({
      profileId: "chat-gw",
      preset: "custom",
      custom: sampleCustomChatProfile.custom,
      model: "deepseek-chat",
    });

    expect(formatCustomHost("https://relay.example.com:8443/v1")).toBe("relay.example.com:8443");
    expect(formatCustomHost("not-a-url")).toBe("not-a-url");
  });

  it("modelOverrides 全字段校验边界、草稿初始化、同步/移除/切预设清理与实时预览合并符合契约", () => {
    const profileWithOverrides: ProviderProfileDto = {
      ...samplePresetProfile,
      modelOverrides: {
        "claude-sonnet-4-5": {
          displayName: "Sonnet 自定义",
          contextWindow: 200_000,
          pricing: { inputPerMillion: 2.0, outputPerMillion: 10.0, cacheReadPerMillion: 0.2 },
        },
        "claude-custom": {
          contextWindow: 128_000,
          maxOutputTokens: 16_384,
        },
      },
      resolvedModels: {
        "claude-sonnet-4-5": {
          displayName: "Sonnet 自定义",
          contextWindow: 200_000,
          contextWindowSource: "override",
          maxOutputTokens: 64_000,
          pricing: { inputPerMillion: 2.0, outputPerMillion: 10.0, cacheReadPerMillion: 0.2 },
          pricingSource: "override",
        },
        "claude-haiku-3-5": {
          displayName: "Claude Haiku 3.5",
          contextWindow: 200_000,
          contextWindowSource: "catalog",
          pricing: { inputPerMillion: 0.8, outputPerMillion: 4.0 },
          pricingSource: "catalog",
        },
        "claude-custom": {
          contextWindow: 128_000,
          contextWindowSource: "override",
          maxOutputTokens: 16_384,
        },
      },
    };
    let draft = createDraftFromProfile(profileWithOverrides, "ant-main", "claude-sonnet-4-5");
    expect(draft.modelOverrideInputs).toEqual({
      "claude-sonnet-4-5": {
        displayName: "Sonnet 自定义",
        contextWindow: "200000",
        maxOutputTokens: "",
        inputPerMillion: "2",
        outputPerMillion: "10",
        cacheReadPerMillion: "0.2",
        cacheWritePerMillion: "",
      },
      "claude-custom": {
        displayName: "",
        contextWindow: "128000",
        maxOutputTokens: "16384",
        inputPerMillion: "",
        outputPerMillion: "",
        cacheReadPerMillion: "",
        cacheWritePerMillion: "",
      },
    });

    // 清空已加载的原覆写字段时，实时预览立即隐去已删覆写值，避免误展示旧覆写。
    const clearedWindowPreview = resolveEffectiveModelMeta(
      draft.resolvedModels["claude-sonnet-4-5"],
      draft.baseModelOverrides["claude-sonnet-4-5"],
      { ...EMPTY_MODEL_OVERRIDE_INPUT, displayName: "Sonnet 自定义" },
    );
    expect(clearedWindowPreview.contextWindow).toBeUndefined();
    expect(clearedWindowPreview.pricing).toBeUndefined();
    expect(clearedWindowPreview.displayName).toBe("Sonnet 自定义");

    // 更新覆写与全空恢复默认
    draft = setModelOverrideInput(draft, "claude-haiku-3-5", {
      ...EMPTY_MODEL_OVERRIDE_INPUT,
      displayName: " Haiku 极速 ",
      contextWindow: "64000",
      maxOutputTokens: "2000000",
      inputPerMillion: "0",
      outputPerMillion: "0",
      cacheReadPerMillion: "0.005",
    });
    draft = setModelOverrideInput(draft, "claude-custom", EMPTY_MODEL_OVERRIDE_INPUT);
    expect(draft.modelOverrideInputs["claude-custom"]).toBeUndefined();
    expect(draft.modelOverrideInputs["claude-haiku-3-5"]?.maxOutputTokens).toBe("2000000");

    // 移除模型同步清理对应覆写键与 resolvedModels
    draft = removeModelFromDraft(draft, "claude-haiku-3-5");
    expect(draft.modelOverrideInputs["claude-haiku-3-5"]).toBeUndefined();
    expect(draft.resolvedModels["claude-haiku-3-5"]).toBeUndefined();

    // 校验边界：窗口 < 1024 / > 10_000_000、最大输出 > 2_000_000、展示名超 160 字符或含控制字符、单价缺配或越界均拦截。
    const badInputs = [
      { ...EMPTY_MODEL_OVERRIDE_INPUT, contextWindow: "512" },
      { ...EMPTY_MODEL_OVERRIDE_INPUT, contextWindow: "10000001" },
      { ...EMPTY_MODEL_OVERRIDE_INPUT, maxOutputTokens: "0" },
      { ...EMPTY_MODEL_OVERRIDE_INPUT, maxOutputTokens: "2000001" },
      { ...EMPTY_MODEL_OVERRIDE_INPUT, displayName: "a".repeat(161) },
      { ...EMPTY_MODEL_OVERRIDE_INPUT, displayName: "bad\u0007name" },
      { ...EMPTY_MODEL_OVERRIDE_INPUT, inputPerMillion: "1.5" },
      { ...EMPTY_MODEL_OVERRIDE_INPUT, inputPerMillion: "1", outputPerMillion: "100000.1" },
      { ...EMPTY_MODEL_OVERRIDE_INPUT, inputPerMillion: "1", outputPerMillion: "2", cacheReadPerMillion: "-0.1" },
    ];
    for (const bad of badInputs) {
      const invalidDraft = setModelOverrideInput(draft, "claude-sonnet-4-5", bad);
      const invalidResult = validateDraftModelOverrides(invalidDraft);
      expect(invalidResult.ok).toBe(false);
      if (!invalidResult.ok) {
        expect(invalidResult.modelId).toBe("claude-sonnet-4-5");
      }
    }

    // 同步模型保留仍在列表内的自定义模型覆写，更新 synced resolvedModels 并清理已消失同步模型。
    const syncedDraft = applySyncedModelsToDraft(
      setModelOverrideInput(draft, "claude-custom", {
        ...EMPTY_MODEL_OVERRIDE_INPUT,
        contextWindow: "131072",
        maxOutputTokens: "32768",
        inputPerMillion: "0.5",
        outputPerMillion: "1.5",
        cacheWritePerMillion: "0.625",
      }),
      ["claude-opus-4-1"],
      {
        "claude-opus-4-1": {
          displayName: "Claude Opus 4.1",
          contextWindow: 200_000,
          contextWindowSource: "catalog",
          pricing: { inputPerMillion: 15, outputPerMillion: 75 },
          pricingSource: "catalog",
        },
      },
    );
    expect(syncedDraft.modelOverrideInputs["claude-sonnet-4-5"]).toBeUndefined();
    expect(syncedDraft.resolvedModels["claude-sonnet-4-5"]).toBeUndefined();
    expect(syncedDraft.resolvedModels["claude-opus-4-1"]?.displayName).toBe("Claude Opus 4.1");
    expect(syncedDraft.resolvedModels["claude-custom"]?.contextWindow).toBe(128_000);

    // 空白条目不写入 modelOverrides；合法草稿完整输出规范化稀疏结构。
    const withBlankDraft = setModelOverrideInput(syncedDraft, "claude-opus-4-1", {
      ...EMPTY_MODEL_OVERRIDE_INPUT,
      displayName: "   ",
    });
    const validated = validateDraftModelOverrides(withBlankDraft);
    expect(validated).toEqual({
      ok: true,
      value: {
        "claude-custom": {
          contextWindow: 131_072,
          maxOutputTokens: 32_768,
          pricing: {
            inputPerMillion: 0.5,
            outputPerMillion: 1.5,
            cacheWritePerMillion: 0.625,
          },
        },
      },
    });
    const payload = buildSaveProfilePayload(withBlankDraft, {});
    expect(payload.modelOverrides).toEqual(validated.ok ? validated.value : {});
    expect(formatContextWindowCompact(131_072)).toBe("131k");

    // 新建草稿切换服务商预设时清空旧模型覆写与 resolvedModels。
    const newDraft = setModelOverrideInput(
      createNewDraft(TEST_PRESETS, [], [], "zhipu"),
      "glm-5.4",
      { ...EMPTY_MODEL_OVERRIDE_INPUT, contextWindow: "128000" },
    );
    const switched = applyPresetChangeToDraft(newDraft, "dashscope", TEST_PRESETS, [], []);
    expect(switched.modelOverrideInputs).toEqual({});
    expect(switched.baseModelOverrides).toEqual({});
    expect(switched.resolvedModels).toEqual({});
  });

  it("model-overrides-draft 各字段单点边界校验与 collectValidModelOverrides 空条目剔除", () => {
    expect(parseModelDisplayNameInput("  ")).toEqual({ ok: true, value: null });
    expect(parseModelDisplayNameInput("  Claude 4.5  ")).toEqual({ ok: true, value: "Claude 4.5" });
    expect(parseModelDisplayNameInput("a".repeat(160))).toEqual({ ok: true, value: "a".repeat(160) });
    expect(parseModelDisplayNameInput("a".repeat(161)).ok).toBe(false);
    expect(parseModelDisplayNameInput("bad\nname").ok).toBe(false);

    expect(parseModelContextWindowInput("")).toEqual({ ok: true, value: null });
    expect(parseModelContextWindowInput("1024")).toEqual({ ok: true, value: 1_024 });
    expect(parseModelContextWindowInput("10000000")).toEqual({ ok: true, value: 10_000_000 });
    expect(parseModelContextWindowInput("1023").ok).toBe(false);
    expect(parseModelContextWindowInput("10000001").ok).toBe(false);

    expect(parseModelMaxOutputTokensInput("")).toEqual({ ok: true, value: null });
    expect(parseModelMaxOutputTokensInput("1")).toEqual({ ok: true, value: 1 });
    expect(parseModelMaxOutputTokensInput("2000000")).toEqual({ ok: true, value: 2_000_000 });
    expect(parseModelMaxOutputTokensInput("0").ok).toBe(false);
    expect(parseModelMaxOutputTokensInput("2000001").ok).toBe(false);

    expect(parseModelPriceInput("", "输入单价")).toEqual({ ok: true, value: null });
    expect(parseModelPriceInput("0", "输入单价")).toEqual({ ok: true, value: 0 });
    expect(parseModelPriceInput("100000", "输入单价")).toEqual({ ok: true, value: 100_000 });
    expect(parseModelPriceInput(".5", "输入单价")).toEqual({ ok: true, value: 0.5 });
    expect(parseModelPriceInput("100000.01", "输入单价").ok).toBe(false);
    expect(parseModelPriceInput("-1", "输入单价").ok).toBe(false);

    expect(
      collectValidModelOverrides({
        " gpt-5 ": { ...EMPTY_MODEL_OVERRIDE_INPUT, displayName: " GPT-5 " },
        "empty-model": { ...EMPTY_MODEL_OVERRIDE_INPUT, displayName: "   " },
        "bad-price": { ...EMPTY_MODEL_OVERRIDE_INPUT, inputPerMillion: "1" },
      }),
    ).toEqual({
      "gpt-5": { displayName: "GPT-5" },
    });

    // 极小正单价（< 1e-6）往返草稿初始化不得转为科学计数法而触发校验失败。
    const tinyPriceDraft = createDraftFromProfile(
      {
        ...samplePresetProfile,
        modelOverrides: {
          "claude-sonnet-4-5": {
            pricing: {
              inputPerMillion: 0.0000005,
              outputPerMillion: 0.0000015,
              cacheReadPerMillion: 1e-8,
            },
          },
        },
      },
      "ant-main",
      "claude-sonnet-4-5",
    );
    expect(tinyPriceDraft.modelOverrideInputs["claude-sonnet-4-5"]).toEqual({
      displayName: "",
      contextWindow: "",
      maxOutputTokens: "",
      inputPerMillion: "0.0000005",
      outputPerMillion: "0.0000015",
      cacheReadPerMillion: "0.00000001",
      cacheWritePerMillion: "",
    });
    expect(validateDraftModelOverrides(tinyPriceDraft)).toEqual({
      ok: true,
      value: {
        "claude-sonnet-4-5": {
          pricing: {
            inputPerMillion: 0.0000005,
            outputPerMillion: 0.0000015,
            cacheReadPerMillion: 1e-8,
          },
        },
      },
    });
  });
});
