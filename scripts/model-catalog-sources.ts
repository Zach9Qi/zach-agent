/** 上游模型目录数据源拉取与格式转换（models.dev 与 OpenRouter）。 */
import { readFileSync } from "node:fs";
import { resolve } from "node:path";

import {
  buildCatalogPricing,
  buildPricingTier,
  type CatalogModelSpec,
  type CatalogPricing,
  type ContextPricingTier,
  dedupeAndSortTiers,
  hasTextOutputModality,
  inferSupportsVision,
  isBatchModelId,
  MAX_CONTEXT_WINDOW,
  MAX_MAX_OUTPUT,
  MIN_CONTEXT_WINDOW,
  MIN_MAX_OUTPUT,
  type ModelsDevCost,
  type ModelsDevModel,
  type ModelsDevTier,
  normalizeDisplayName,
  type OpenRouterModel,
  type OpenRouterOverride,
  parseBoundedInt,
  parseFinitePrice,
  parseOpenRouterPerMillion,
} from "./model-catalog-schema";

export const MODELS_DEV_URL = "https://models.dev/api.json";
export const OPENROUTER_MODELS_URL = "https://openrouter.ai/api/v1/models";
export const REMOTE_FETCH_TIMEOUT_MS = 30_000;

function convertModelsDevCost(cost: ModelsDevCost | undefined): CatalogPricing | undefined {
  if (!cost || typeof cost !== "object") return undefined;
  const input = parseFinitePrice(cost.input);
  const output = parseFinitePrice(cost.output);
  if (input === undefined || output === undefined) return undefined;

  const cacheRead = parseFinitePrice(cost.cache_read);
  const cacheWrite = parseFinitePrice(cost.cache_write);
  const tiers: ContextPricingTier[] = [];

  if (Array.isArray(cost.tiers)) {
    for (const rawTier of cost.tiers as ModelsDevTier[]) {
      if (!rawTier || typeof rawTier !== "object") continue;
      if (rawTier.tier?.type !== "context") continue;
      const threshold = parseBoundedInt(rawTier.tier.size, 1, MAX_CONTEXT_WINDOW);
      if (threshold === undefined) continue;
      tiers.push(
        buildPricingTier(
          threshold,
          parseFinitePrice(rawTier.input) ?? input,
          parseFinitePrice(rawTier.output) ?? output,
          parseFinitePrice(rawTier.cache_read),
          parseFinitePrice(rawTier.cache_write),
        ),
      );
    }
  } else if (cost.context_over_200k && typeof cost.context_over_200k === "object") {
    const over = cost.context_over_200k;
    tiers.push(
      buildPricingTier(
        200_000,
        parseFinitePrice(over.input) ?? input,
        parseFinitePrice(over.output) ?? output,
        parseFinitePrice(over.cache_read),
        parseFinitePrice(over.cache_write),
      ),
    );
  }

  return buildCatalogPricing(input, output, cacheRead, cacheWrite, dedupeAndSortTiers(tiers));
}

export function convertModelsDevModel(
  id: string,
  model: ModelsDevModel,
): CatalogModelSpec | undefined {
  if (!hasTextOutputModality(model.modalities?.output)) return undefined;
  const contextWindow = parseBoundedInt(
    model.limit?.context,
    MIN_CONTEXT_WINDOW,
    MAX_CONTEXT_WINDOW,
  );
  if (contextWindow === undefined) return undefined;

  const maxOutputTokens = parseBoundedInt(model.limit?.output, MIN_MAX_OUTPUT, MAX_MAX_OUTPUT);
  const pricing = convertModelsDevCost(model.cost);
  const supportsVision = inferSupportsVision(model.modalities?.input);
  return {
    displayName: normalizeDisplayName(model.name, id),
    contextWindow,
    ...(maxOutputTokens !== undefined ? { maxOutputTokens } : {}),
    ...(pricing !== undefined ? { pricing } : {}),
    ...(supportsVision !== undefined ? { supportsVision } : {}),
  };
}

function convertOpenRouterPricing(
  raw: OpenRouterModel["pricing"],
): CatalogPricing | undefined {
  if (!raw || typeof raw !== "object") return undefined;
  const input = parseOpenRouterPerMillion(raw.prompt);
  const output = parseOpenRouterPerMillion(raw.completion);
  if (input === undefined || output === undefined) return undefined;

  const cacheRead = parseOpenRouterPerMillion(raw.input_cache_read);
  const cacheWrite = parseOpenRouterPerMillion(raw.input_cache_write);
  const tiers: ContextPricingTier[] = [];
  if (Array.isArray(raw.overrides)) {
    for (const ov of raw.overrides as OpenRouterOverride[]) {
      if (!ov || typeof ov !== "object") continue;
      const threshold = parseBoundedInt(ov.min_prompt_tokens, 1, MAX_CONTEXT_WINDOW);
      if (threshold === undefined) continue;
      tiers.push(
        buildPricingTier(
          threshold,
          parseOpenRouterPerMillion(ov.prompt) ?? input,
          parseOpenRouterPerMillion(ov.completion) ?? output,
          parseOpenRouterPerMillion(ov.input_cache_read),
          parseOpenRouterPerMillion(ov.input_cache_write),
        ),
      );
    }
  }
  return buildCatalogPricing(input, output, cacheRead, cacheWrite, dedupeAndSortTiers(tiers));
}

export function convertOpenRouterModel(
  model: OpenRouterModel,
): [string, CatalogModelSpec] | undefined {
  if (typeof model.id !== "string") return undefined;
  const id = model.id.trim();
  if (!id || isBatchModelId(id)) return undefined;
  if (!hasTextOutputModality(model.architecture?.output_modalities)) return undefined;

  const contextWindow = parseBoundedInt(
    model.context_length,
    MIN_CONTEXT_WINDOW,
    MAX_CONTEXT_WINDOW,
  );
  if (contextWindow === undefined) return undefined;

  const maxOutputTokens = parseBoundedInt(
    model.top_provider?.max_completion_tokens,
    MIN_MAX_OUTPUT,
    MAX_MAX_OUTPUT,
  );
  const pricing = convertOpenRouterPricing(model.pricing);
  const supportsVision = inferSupportsVision(model.architecture?.input_modalities);

  return [
    id,
    {
      displayName: normalizeDisplayName(model.name, id),
      contextWindow,
      ...(maxOutputTokens !== undefined ? { maxOutputTokens } : {}),
      ...(pricing !== undefined ? { pricing } : {}),
      ...(supportsVision !== undefined ? { supportsVision } : {}),
    },
  ];
}

function isTimeoutError(err: unknown): boolean {
  if (typeof err !== "object" || err === null || !("name" in err)) return false;
  return err.name === "TimeoutError" || err.name === "AbortError";
}

function errorMessage(err: unknown): string {
  if (err instanceof Error) return err.message;
  if (typeof err === "object" && err !== null && "message" in err && typeof err.message === "string") {
    return err.message;
  }
  return String(err);
}

export async function loadJsonSource(
  url: string,
  localPath: string | undefined,
  timeoutMs: number = REMOTE_FETCH_TIMEOUT_MS,
): Promise<unknown> {
  if (localPath) {
    return JSON.parse(readFileSync(resolve(localPath), "utf-8")) as unknown;
  }
  let resp: Response;
  try {
    resp = await fetch(url, {
      headers: { "User-Agent": "zach-agent-catalog-sync/1.0" },
      signal: AbortSignal.timeout(timeoutMs),
    });
  } catch (err: unknown) {
    if (isTimeoutError(err)) {
      throw new Error(`拉取 ${url} 超时（超过 ${timeoutMs}ms）`, { cause: err });
    }
    throw new Error(`拉取 ${url} 网络失败：${errorMessage(err)}`, { cause: err });
  }
  if (!resp.ok) {
    const statusDetail = resp.statusText ? `${resp.status} ${resp.statusText}` : String(resp.status);
    throw new Error(`拉取 ${url} 失败：HTTP ${statusDetail}`);
  }
  try {
    return (await resp.json()) as unknown;
  } catch (err: unknown) {
    if (isTimeoutError(err)) {
      throw new Error(`拉取 ${url} 超时（超过 ${timeoutMs}ms）`, { cause: err });
    }
    throw new Error(`解析 ${url} 响应 JSON 失败：${errorMessage(err)}`, { cause: err });
  }
}
