import { mkdtempSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { afterEach, describe, expect, it } from "vitest";

import {
  applyOverrides,
  buildCatalog,
  type CatalogModelSpec,
  loadOverrides,
  runCli,
} from "./sync-model-catalog";

const tempDirs: string[] = [];

function makeTempDir(): string {
  const dir = mkdtempSync(join(tmpdir(), "zach-catalog-test-"));
  tempDirs.push(dir);
  return dir;
}

afterEach(() => {
  while (tempDirs.length > 0) {
    const dir = tempDirs.pop();
    if (dir) rmSync(dir, { recursive: true, force: true });
  }
});

describe("sync-model-catalog 目录生成与校验", () => {
  it("空白字符串单价按缺失处理（不误算为 0），显式 0 保留为免费模型", () => {
    const catalog = buildCatalog(
      {
        anthropic: {
          models: {
            "claude-blank-price": {
              name: "Blank Price",
              limit: { context: 200_000, output: 16_384 },
              cost: { input: "", output: "   ", cache_read: "", cache_write: " " },
            },
            "claude-free": {
              name: "Explicit Free",
              limit: { context: 200_000, output: 8_192 },
              cost: { input: "0", output: 0, cache_read: "  " },
            },
          },
        },
      },
      [
        {
          id: "vendor/or-blank-price",
          name: "OR Blank Price",
          context_length: 128_000,
          pricing: { prompt: "", completion: "   ", input_cache_read: "" },
        },
        {
          id: "vendor/or-free:free",
          name: "OR Free",
          context_length: 128_000,
          pricing: { prompt: "0", completion: "0", input_cache_read: "  " },
        },
      ],
      {},
    );

    const blankAnth = catalog.presets.anthropic?.["claude-blank-price"];
    expect(blankAnth?.contextWindow).toBe(200_000);
    expect(blankAnth?.pricing).toBeUndefined();

    const freeAnth = catalog.presets.anthropic?.["claude-free"];
    expect(freeAnth?.pricing).toEqual({ inputPerMillion: 0, outputPerMillion: 0 });

    const blankOr = catalog.presets.openrouter?.["vendor/or-blank-price"];
    expect(blankOr?.contextWindow).toBe(128_000);
    expect(blankOr?.pricing).toBeUndefined();

    const freeOr = catalog.presets.openrouter?.["vendor/or-free:free"];
    expect(freeOr?.pricing).toEqual({ inputPerMillion: 0, outputPerMillion: 0 });
  });

  it("过滤 :batch 异步批处理模型、非文本输出模型与负价格占位，并保持 canonical 原生优先级", () => {
    const catalog = buildCatalog(
      {
        openai: {
          models: {
            "gpt-5": {
              name: "GPT-5 Native",
              limit: { context: 400_000, output: 128_000 },
              cost: { input: 1.25, output: 10 },
            },
            "gpt-5:batch": {
              name: "GPT-5 Batch",
              limit: { context: 400_000 },
              cost: { input: 0.625, output: 5 },
            },
            "dall-e-3": {
              name: "DALL-E 3",
              modalities: { output: ["image"] },
              limit: { context: 4_096 },
            },
            "vendor/resold-skip": {
              name: "Should Skip Canonical",
              limit: { context: 128_000 },
            },
          },
        },
        "alibaba-cn": {
          models: {
            "gpt-5": {
              name: "GPT-5 Resold",
              limit: { context: 128_000 },
              cost: { input: 9.9, output: 19.9 },
            },
            "qwen-batch:BATCH": {
              name: "Qwen Batch",
              limit: { context: 128_000 },
            },
          },
        },
      },
      [
        {
          id: "openai/gpt-5:batch",
          name: "OR Batch",
          context_length: 400_000,
          pricing: { prompt: "0.000001", completion: "0.000002" },
        },
        {
          id: "openrouter/auto",
          name: "Auto Router",
          context_length: 200_000,
          pricing: { prompt: "-1", completion: "-1" },
        },
      ],
      {},
    );

    expect(catalog.presets.openai?.["gpt-5:batch"]).toBeUndefined();
    expect(catalog.presets.openai?.["dall-e-3"]).toBeUndefined();
    expect(catalog.presets.dashscope?.["qwen-batch:BATCH"]).toBeUndefined();
    expect(catalog.presets.openrouter?.["openai/gpt-5:batch"]).toBeUndefined();
    expect(catalog.canonical["gpt-5:batch"]).toBeUndefined();
    expect(catalog.canonical["vendor/resold-skip"]).toBeUndefined();

    // 负价格占位只丢弃 pricing，保留有效窗口。
    expect(catalog.presets.openrouter?.["openrouter/auto"]).toEqual({
      displayName: "Auto Router",
      contextWindow: 200_000,
    });

    // canonical 保留先序原生 openai 定价，不被后序 alibaba-cn 覆盖；预设桶仍各自独立。
    expect(catalog.canonical["gpt-5"]?.pricing?.inputPerMillion).toBe(1.25);
    expect(catalog.presets.dashscope?.["gpt-5"]?.pricing?.inputPerMillion).toBe(9.9);
  });

  it("规整 context_over_200k、models.dev tiers 与 OpenRouter overrides 为升序 contextTiers，且 OpenRouter 不覆盖已有项", () => {
    const catalog = buildCatalog(
      {
        anthropic: {
          models: {
            "claude-tiered": {
              name: "Claude Tiered",
              limit: { context: 1_000_000, output: 64_000 },
              cost: {
                input: 3,
                output: 15,
                cache_read: 0.3,
                context_over_200k: { input: 6, output: 22.5, cache_read: 0.6, cache_write: " " },
              },
            },
          },
        },
        openrouter: {
          models: {
            "anthropic/claude-existing": {
              name: "From models.dev",
              limit: { context: 200_000 },
              cost: { input: 3, output: 15 },
            },
          },
        },
        deepseek: {
          models: {
            "ds-multi-tier": {
              name: "DS Multi Tier",
              limit: { context: 1_000_000 },
              cost: {
                input: 1,
                output: 2,
                tiers: [
                  { tier: { type: "batch", size: 100_000 }, input: 0.5, output: 1 },
                  { tier: { type: "context", size: 500_000 }, input: 4, output: 8 },
                  { tier: { type: "context", size: 200_000 }, input: 2, output: 4, cache_read: "" },
                ],
              },
            },
          },
        },
      },
      [
        {
          id: "anthropic/claude-existing",
          name: "Should Not Overwrite",
          context_length: 999_999,
          pricing: { prompt: "0.000009", completion: "0.000019" },
        },
        {
          id: "google/gemini-or-tiered",
          name: "Gemini OR Tiered",
          context_length: 1_000_000,
          top_provider: { max_completion_tokens: 65_536 },
          pricing: {
            prompt: "0.00000125",
            completion: "0.00001",
            overrides: [
              { min_prompt_tokens: 200_000, prompt: "0.0000025", completion: "0.000015" },
              { min_prompt_tokens: 128_000, prompt: "0.000002", completion: "" },
            ],
          },
        },
      ],
      {},
    );

    expect(catalog.presets.anthropic?.["claude-tiered"]?.pricing?.contextTiers).toEqual([
      {
        aboveInputTokens: 200_000,
        inputPerMillion: 6,
        outputPerMillion: 22.5,
        cacheReadPerMillion: 0.6,
      },
    ]);
    expect(catalog.presets.deepseek?.["ds-multi-tier"]?.pricing?.contextTiers).toEqual([
      { aboveInputTokens: 200_000, inputPerMillion: 2, outputPerMillion: 4 },
      { aboveInputTokens: 500_000, inputPerMillion: 4, outputPerMillion: 8 },
    ]);
    // OpenRouter 已有 models.dev 条目不被覆盖
    expect(catalog.presets.openrouter?.["anthropic/claude-existing"]?.displayName).toBe(
      "From models.dev",
    );
    // OpenRouter 补充缺失模型，并按阈值升序规整 overrides（空白 completion 回退基础输出价 10）
    expect(catalog.presets.openrouter?.["google/gemini-or-tiered"]).toEqual({
      displayName: "Gemini OR Tiered",
      contextWindow: 1_000_000,
      maxOutputTokens: 65_536,
      pricing: {
        inputPerMillion: 1.25,
        outputPerMillion: 10,
        contextTiers: [
          { aboveInputTokens: 128_000, inputPerMillion: 2, outputPerMillion: 10 },
          { aboveInputTokens: 200_000, inputPerMillion: 2.5, outputPerMillion: 15 },
        ],
      },
    });
  });

  it("loadOverrides 缺失文件返回空对象，语法错误或非对象 JSON 显式抛错", () => {
    const dir = makeTempDir();
    expect(loadOverrides(join(dir, "missing.json"))).toEqual({});

    const badJsonPath = join(dir, "bad.json");
    writeFileSync(badJsonPath, "{ broken json", "utf-8");
    expect(() => loadOverrides(badJsonPath)).toThrow();

    const arrayJsonPath = join(dir, "array.json");
    writeFileSync(arrayJsonPath, "[]", "utf-8");
    expect(() => loadOverrides(arrayJsonPath)).toThrow(/JSON 对象/);
  });

  it("applyOverrides 严格校验覆写字段范围并拒绝越界、负价、空白单价与不完整新模型", () => {
    const bucket: Record<string, CatalogModelSpec> = {
      "gpt-5": {
        displayName: "GPT-5",
        contextWindow: 400_000,
        maxOutputTokens: 128_000,
      },
    };
    applyOverrides(bucket, {
      "gpt-5": { displayName: "GPT-5 Custom", maxOutputTokens: 64_000 },
      "custom-new": {
        displayName: "Custom New",
        contextWindow: 131_072,
        pricing: {
          inputPerMillion: 1.5,
          outputPerMillion: 6,
          contextTiers: [
            { aboveInputTokens: 100_000, inputPerMillion: 3, outputPerMillion: 12 },
          ],
        },
      },
    });
    expect(bucket["gpt-5"]).toEqual({
      displayName: "GPT-5 Custom",
      contextWindow: 400_000,
      maxOutputTokens: 64_000,
    });
    expect(bucket["custom-new"]?.contextWindow).toBe(131_072);

    expect(() => applyOverrides({ ...bucket }, { "gpt-5": { contextWindow: 512 } })).toThrow(
      /contextWindow/,
    );
    expect(() =>
      applyOverrides(
        { ...bucket },
        { "gpt-5": { pricing: { inputPerMillion: -1, outputPerMillion: 2 } } },
      ),
    ).toThrow(/pricing/);
    expect(() =>
      applyOverrides(
        { ...bucket },
        {
          "gpt-5": {
            pricing: { inputPerMillion: "" as unknown as number, outputPerMillion: 2 },
          },
        },
      ),
    ).toThrow(/pricing/);
    expect(() =>
      applyOverrides({ ...bucket }, { "missing-window": { displayName: "No Window" } }),
    ).toThrow(/contextWindow/);
  });

  it("离线 CLI 生成与 --check 校验幂等，文件漂移时返回非零退出码且不改写原文件", async () => {
    const dir = makeTempDir();
    const modelsDevPath = join(dir, "models-dev.json");
    const openRouterPath = join(dir, "openrouter.json");
    const overridesPath = join(dir, "overrides.json");
    const outputPath = join(dir, "catalog.generated.json");

    writeFileSync(
      modelsDevPath,
      JSON.stringify({
        anthropic: {
          models: {
            "claude-sonnet-4-6": {
              name: "Claude Sonnet 4.6",
              limit: { context: 1_000_000, output: 64_000 },
              cost: { input: 3, output: 15 },
            },
          },
        },
      }),
      "utf-8",
    );
    writeFileSync(
      openRouterPath,
      JSON.stringify({
        data: [
          {
            id: "openai/gpt-5",
            name: "OpenAI: GPT-5",
            context_length: 400_000,
            pricing: { prompt: "0.00000125", completion: "0.00001" },
          },
        ],
      }),
      "utf-8",
    );
    writeFileSync(overridesPath, JSON.stringify({ presets: {}, canonical: {} }), "utf-8");

    const baseArgs = [
      "--input-models-dev",
      modelsDevPath,
      "--input-openrouter",
      openRouterPath,
      "--overrides",
      overridesPath,
      "--output",
      outputPath,
    ];

    expect(await runCli(baseArgs)).toBe(0);
    const generated = readFileSync(outputPath, "utf-8");
    expect(generated.endsWith("\n")).toBe(true);
    expect(generated.trim().includes("\n")).toBe(false);

    expect(await runCli([...baseArgs, "--check"])).toBe(0);

    // 制造内容漂移：--check 返回 1 且不覆盖目标文件。
    writeFileSync(outputPath, '{"schemaVersion":1,"sources":[],"presets":{},"canonical":{}}\n');
    expect(await runCli([...baseArgs, "--check"])).toBe(1);
    expect(readFileSync(outputPath, "utf-8")).toContain('"sources":[]');
  });
});
