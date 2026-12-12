import { mkdtempSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { dirname, join, resolve } from "node:path";
import { fileURLToPath } from "node:url";
import { afterEach, describe, expect, it, vi } from "vitest";

import { CANONICAL_PROVIDER_PRIORITY, PRESET_TO_MODELS_DEV } from "./model-catalog-schema";
import { loadJsonSource, REMOTE_FETCH_TIMEOUT_MS } from "./model-catalog-sources";
import {
  applyOverrides,
  buildCatalog,
  type CatalogModelSpec,
  loadOverrides,
  runCli,
} from "./sync-model-catalog";

const REPO_ROOT = resolve(dirname(fileURLToPath(import.meta.url)), "..");

const tempDirs: string[] = [];

function makeTempDir(): string {
  const dir = mkdtempSync(join(tmpdir(), "zach-catalog-test-"));
  tempDirs.push(dir);
  return dir;
}

afterEach(() => {
  vi.unstubAllGlobals();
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

  it("--check 目标快照文件缺失时输出中文生成指引并返回 1（不裸抛 ENOENT）", async () => {
    const dir = makeTempDir();
    const modelsDevPath = join(dir, "models-dev.json");
    const overridesPath = join(dir, "overrides.json");
    const missingOutputPath = join(dir, "does-not-exist.generated.json");

    writeFileSync(modelsDevPath, JSON.stringify({}), "utf-8");
    writeFileSync(overridesPath, JSON.stringify({}), "utf-8");

    const chunks: string[] = [];
    const stderrSpy = vi.spyOn(process.stderr, "write").mockImplementation((chunk) => {
      chunks.push(typeof chunk === "string" ? chunk : Buffer.from(chunk).toString("utf-8"));
      return true;
    });

    const code = await runCli([
      "--input-models-dev",
      modelsDevPath,
      "--no-openrouter",
      "--overrides",
      overridesPath,
      "--output",
      missingOutputPath,
      "--check",
    ]);

    expect(code).toBe(1);
    expect(stderrSpy).toHaveBeenCalled();
    const stderrText = chunks.join("");
    expect(stderrText).toContain(missingOutputPath);
    expect(stderrText).toContain("bun run catalog:sync");
    expect(stderrText).not.toContain("ENOENT");
  });

  it("loadJsonSource 为远端请求注入超时 AbortSignal 并给出超时/网络/HTTP/JSON 错误上下文", async () => {
    expect(REMOTE_FETCH_TIMEOUT_MS).toBeGreaterThanOrEqual(5_000);
    const url = "https://example.invalid/catalog.json";

    let capturedSignal: AbortSignal | null | undefined;
    vi.stubGlobal(
      "fetch",
      vi.fn(async (_input: string | URL | Request, init?: RequestInit) => {
        capturedSignal = init?.signal;
        return new Response(JSON.stringify({ ok: true }), { status: 200 });
      }),
    );
    expect(await loadJsonSource(url, undefined, 5_000)).toEqual({ ok: true });
    expect(capturedSignal).toBeInstanceOf(AbortSignal);

    vi.stubGlobal(
      "fetch",
      vi.fn(async () => {
        throw new DOMException("The operation was aborted due to timeout", "TimeoutError");
      }),
    );
    await expect(loadJsonSource(url, undefined, 1_234)).rejects.toThrow(
      `拉取 ${url} 超时（超过 1234ms）`,
    );

    vi.stubGlobal(
      "fetch",
      vi.fn(async () => {
        throw new TypeError("socket hang up");
      }),
    );
    await expect(loadJsonSource(url, undefined, 5_000)).rejects.toThrow(
      `拉取 ${url} 网络失败：socket hang up`,
    );

    vi.stubGlobal(
      "fetch",
      vi.fn(async () => new Response("upstream down", { status: 503, statusText: "Service Unavailable" })),
    );
    await expect(loadJsonSource(url, undefined, 5_000)).rejects.toThrow(
      `拉取 ${url} 失败：HTTP 503 Service Unavailable`,
    );

    vi.stubGlobal(
      "fetch",
      vi.fn(async () => new Response("not-json", { status: 200 })),
    );
    await expect(loadJsonSource(url, undefined, 5_000)).rejects.toThrow(
      `解析 ${url} 响应 JSON 失败`,
    );

    vi.stubGlobal(
      "fetch",
      vi.fn(async () => ({
        ok: true,
        status: 200,
        statusText: "OK",
        json: async () => {
          throw new DOMException("body timed out", "TimeoutError");
        },
      })),
    );
    await expect(loadJsonSource(url, undefined, 2_345)).rejects.toThrow(
      `拉取 ${url} 超时（超过 2345ms）`,
    );
  });

  it("PRESET_TO_MODELS_DEV 与 CANONICAL_PROVIDER_PRIORITY 和 Rust 内置预设注册表严格一致", () => {
    const stripLineComments = (src: string) => src.replace(/\/\/[^\n]*/g, "");
    const presetsRs = stripLineComments(
      readFileSync(
        resolve(REPO_ROOT, "crates", "runtime-config", "src", "provider_presets.rs"),
        "utf-8",
      ),
    );
    const presetsBlockMatch = /pub const PROVIDER_PRESETS:\s*&\[ProviderPresetSpec\]\s*=\s*&\[([\s\S]*?)\n\];/.exec(
      presetsRs,
    );
    expect(presetsBlockMatch?.[1], "无法解析 provider_presets.rs::PROVIDER_PRESETS").toBeDefined();
    const rustPresetIds = [
      ...(presetsBlockMatch?.[1] ?? "").matchAll(/id:\s*ProviderPresetIdDto::([A-Za-z0-9_]+)/g),
    ].map((m) => (m[1] ?? "").toLowerCase());
    expect(rustPresetIds.length).toBeGreaterThanOrEqual(7);
    expect(new Set(rustPresetIds).size).toBe(rustPresetIds.length);

    const schemaPresetKeys = Object.keys(PRESET_TO_MODELS_DEV).sort();
    expect(schemaPresetKeys).toEqual([...rustPresetIds].sort());

    // canonical 优先级列表无重复、不含转售聚合网关 openrouter，且覆盖除 openrouter 外的全部内置原生预设厂商。
    expect(CANONICAL_PROVIDER_PRIORITY.length).toBeGreaterThan(0);
    expect(new Set(CANONICAL_PROVIDER_PRIORITY).size).toBe(CANONICAL_PROVIDER_PRIORITY.length);
    expect(CANONICAL_PROVIDER_PRIORITY).not.toContain("openrouter");
    for (const [presetId, mdProviderId] of Object.entries(PRESET_TO_MODELS_DEV)) {
      if (presetId === "openrouter") continue;
      expect(
        CANONICAL_PROVIDER_PRIORITY,
        `CANONICAL_PROVIDER_PRIORITY 缺少内置预设 ${presetId} 对应的 models.dev 厂商 ${mdProviderId}`,
      ).toContain(mdProviderId);
    }
  });

  it("从 models.dev 与 OpenRouter 提取 supportsVision 三态，支持覆写且缺模态时省略不写 false/null", () => {
    const catalog = buildCatalog(
      {
        anthropic: {
          models: {
            "claude-vision": {
              name: "Claude Vision",
              modalities: { input: ["text", "Image"], output: ["text"] },
              limit: { context: 200_000 },
            },
            "claude-text": {
              name: "Claude Text",
              modalities: { input: ["text"], output: ["text"] },
              limit: { context: 200_000 },
            },
            "claude-missing-mod": {
              name: "Claude Missing Mod",
              limit: { context: 200_000 },
            },
            "claude-empty-mod": {
              name: "Claude Empty Mod",
              modalities: { input: [], output: ["text"] },
              limit: { context: 200_000 },
            },
          },
        },
      },
      [
        {
          id: "vendor/or-vision",
          name: "OR Vision",
          context_length: 128_000,
          architecture: { input_modalities: ["TEXT", "image"], output_modalities: ["text"] },
        },
        {
          id: "vendor/or-text",
          name: "OR Text",
          context_length: 128_000,
          architecture: { input_modalities: ["text", "audio"], output_modalities: ["text"] },
        },
        {
          id: "vendor/or-missing-mod",
          name: "OR Missing Mod",
          context_length: 128_000,
          architecture: { output_modalities: ["text"] },
        },
      ],
      {
        presets: {
          anthropic: {
            "claude-vision": { supportsVision: false },
            "claude-missing-mod": { supportsVision: true },
          },
        },
        canonical: {
          "claude-text": { supportsVision: true },
        },
      },
    );

    // 1. models.dev 三态（未覆写前/覆写后）
    expect(catalog.canonical["claude-vision"]?.supportsVision).toBe(true);
    expect(catalog.canonical["claude-text"]?.supportsVision).toBe(true); // 被 canonical 覆写为 true
    expect(catalog.presets.anthropic?.["claude-vision"]?.supportsVision).toBe(false); // 被 preset 覆写为 false
    expect(catalog.presets.anthropic?.["claude-text"]?.supportsVision).toBe(false);
    expect(catalog.presets.anthropic?.["claude-missing-mod"]?.supportsVision).toBe(true);

    const missingMod = catalog.canonical["claude-missing-mod"];
    expect(missingMod).toBeDefined();
    expect("supportsVision" in (missingMod ?? {})).toBe(false);

    const emptyMod = catalog.presets.anthropic?.["claude-empty-mod"];
    expect(emptyMod).toBeDefined();
    expect("supportsVision" in (emptyMod ?? {})).toBe(false);

    // 2. OpenRouter 三态
    expect(catalog.presets.openrouter?.["vendor/or-vision"]?.supportsVision).toBe(true);
    expect(catalog.presets.openrouter?.["vendor/or-text"]?.supportsVision).toBe(false);
    const orMissing = catalog.presets.openrouter?.["vendor/or-missing-mod"];
    expect(orMissing).toBeDefined();
    expect("supportsVision" in (orMissing ?? {})).toBe(false);

    // 3. 序列化后绝对不含 null
    expect(JSON.stringify(catalog)).not.toContain('"supportsVision":null');

    // 4. applyOverrides 保留未改动字段并拒绝非布尔 supportsVision
    const bucket: Record<string, CatalogModelSpec> = {
      "m-vision": {
        displayName: "M Vision",
        contextWindow: 128_000,
        supportsVision: true,
      },
    };
    applyOverrides(bucket, { "m-vision": { displayName: "M Vision Renamed" } });
    expect(bucket["m-vision"]?.supportsVision).toBe(true);

    for (const badVal of [null, "true", 1]) {
      expect(() =>
        applyOverrides(
          { ...bucket },
          { "m-vision": { supportsVision: badVal as unknown as boolean } },
        ),
      ).toThrow(/supportsVision/);
    }
  });
});
