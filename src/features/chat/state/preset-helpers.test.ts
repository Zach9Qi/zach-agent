import { describe, expect, it } from "vitest";

import type { RuntimeStatusDto } from "@/types/ipc-provider";

import {
  buildEffectivePromptPreviewInput,
  resolvePresetDefaultEffort,
  resolvePresetDefaultModel,
} from "./preset-helpers";

function makeRuntimeStatus(overrides?: Partial<RuntimeStatusDto>): RuntimeStatusDto {
  return {
    platform: "windows",
    activeProfileId: "openai-main",
    activeModel: "gpt-5.4",
    defaultModelMode: "recent",
    defaultModel: null,
    reasoningEffort: null,
    defaultReasoningEffort: "medium",
    supportedReasoningEfforts: ["low", "medium", "high"],
    maxSteps: null,
    autoCompactEnabled: true,
    autoCompactThresholdPercent: 85,
    providerPresets: [],
    favoriteModels: [],
    recentModels: [],
    profiles: [
      {
        id: "openai-main",
        name: "OpenAI 官方",
        preset: "openai",
        protocol: "openai_responses",
        baseUrl: "https://api.openai.com/v1",
        maxOutputTokens: null,
        syncedModels: ["gpt-5.4", "shared-model"],
        customModels: [],
        supportsModelListing: true,
        apiKeyConfigured: true,
        modelOverrides: {},
        resolvedModels: {},
      },
      {
        id: "ant-configured",
        name: "Anthropic 已配密钥",
        preset: "anthropic",
        protocol: "anthropic_messages",
        baseUrl: "https://api.anthropic.com",
        maxOutputTokens: null,
        syncedModels: ["claude-sonnet-4-5", "shared-model"],
        customModels: ["claude-opus-4-1"],
        supportsModelListing: true,
        apiKeyConfigured: true,
        modelOverrides: {},
        resolvedModels: {},
      },
      {
        id: "relay-nokey",
        name: "未配密钥网关",
        preset: "custom",
        protocol: "openai_chat_completions",
        baseUrl: "https://relay.example.com",
        maxOutputTokens: null,
        syncedModels: ["deepseek-chat"],
        customModels: [],
        supportsModelListing: true,
        apiKeyConfigured: false,
        modelOverrides: {},
        resolvedModels: {},
      },
    ],
    ...overrides,
  };
}

describe("preset-helpers 纯函数解析", () => {
  it("resolvePresetDefaultModel 支持 profileId:model 精确匹配并按激活态/密钥态回退", () => {
    const status = makeRuntimeStatus();

    expect(resolvePresetDefaultModel(null, "gpt-5.4")).toBeNull();
    expect(resolvePresetDefaultModel(status, "   ")).toBeNull();

    // 带 profileId:model 时精准命中非激活 profile
    expect(resolvePresetDefaultModel(status, "ant-configured:claude-opus-4-1")).toEqual({
      profileId: "ant-configured",
      model: "claude-opus-4-1",
    });

    // 同名模型优先命中当前激活 profile，其次已配密钥 profile
    expect(resolvePresetDefaultModel(status, "shared-model")).toEqual({
      profileId: "openai-main",
      model: "shared-model",
    });
    expect(resolvePresetDefaultModel(status, "claude-sonnet-4-5")).toEqual({
      profileId: "ant-configured",
      model: "claude-sonnet-4-5",
    });
    expect(resolvePresetDefaultModel(status, "deepseek-chat")).toEqual({
      profileId: "relay-nokey",
      model: "deepseek-chat",
    });

    // 不存在的模型返回 null
    expect(resolvePresetDefaultModel(status, "unknown-model")).toBeNull();
    expect(resolvePresetDefaultModel(status, "missing:gpt-5.4")).toBeNull();
  });

  it("resolvePresetDefaultEffort 正确处理 none、支持值与不支持值", () => {
    const status = makeRuntimeStatus({ supportedReasoningEfforts: ["low", "medium", "high"] });

    expect(resolvePresetDefaultEffort(null, "high")).toEqual({ apply: false });
    expect(resolvePresetDefaultEffort(status, undefined)).toEqual({ apply: false });
    expect(resolvePresetDefaultEffort(status, "none")).toEqual({ apply: true, effort: null });
    expect(resolvePresetDefaultEffort(status, "high")).toEqual({ apply: true, effort: "high" });
    expect(resolvePresetDefaultEffort(status, "minimal")).toEqual({ apply: false });
  });

  it("buildEffectivePromptPreviewInput 在已有 sessionId 时严格剥离草稿覆盖字段", () => {
    expect(buildEffectivePromptPreviewInput(undefined)).toEqual({});

    expect(
      buildEffectivePromptPreviewInput({
        sessionId: "  sess-42  ",
        presetId: "code-assistant",
        workspaceRoot: "C:/repo",
        approvalMode: "auto_edit",
      }),
    ).toEqual({ sessionId: "sess-42" });

    // 空白新会话未落库时才传递草稿字段，包括显式切回「通用」的 presetId: null
    expect(
      buildEffectivePromptPreviewInput({
        sessionId: "   ",
        presetId: null,
        workspaceRoot: "C:/repo",
        approvalMode: "read_only",
      }),
    ).toEqual({
      presetId: null,
      workspaceRoot: "C:/repo",
      approvalMode: "read_only",
    });
  });
});
