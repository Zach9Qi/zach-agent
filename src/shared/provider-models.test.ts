// @vitest-environment node
import { describe, expect, it } from "vitest";

import { combineModels, profileAvailableModels, PROTOCOL_SHORT_LABELS } from "./provider-models";

describe("provider-models 跨 feature 共享模型与协议元数据", () => {
  it("PROTOCOL_SHORT_LABELS 覆盖全部三种协议", () => {
    expect(PROTOCOL_SHORT_LABELS).toEqual({
      anthropic_messages: "Anthropic",
      openai_chat_completions: "OpenAI Chat",
      openai_responses: "OpenAI Responses",
    });
  });

  it("combineModels 与 profileAvailableModels 保持 synced 优先并去重", () => {
    expect(combineModels(["m1", "m2"], ["m2", "m3"])).toEqual([
      { id: "m1", synced: true, custom: false },
      { id: "m2", synced: true, custom: true },
      { id: "m3", synced: false, custom: true },
    ]);
    expect(
      profileAvailableModels({
        syncedModels: ["claude-sonnet-4", "gpt-5"],
        customModels: ["gpt-5", "custom-model"],
      }),
    ).toEqual(["claude-sonnet-4", "gpt-5", "custom-model"]);
  });
});
