/** 模型目录生成器的共享边界常量、数据结构与基础解析/规整工具。 */

export const MAX_PRICE_PER_MILLION = 100_000;
export const MIN_CONTEXT_WINDOW = 1_024;
export const MAX_CONTEXT_WINDOW = 10_000_000;
export const MIN_MAX_OUTPUT = 1;
export const MAX_MAX_OUTPUT = 2_000_000;

/** 本项目 7 个官方预设 ID 到 models.dev provider ID 的精确映射。 */
export const PRESET_TO_MODELS_DEV: Readonly<Record<string, string>> = {
  anthropic: "anthropic",
  openai: "openai",
  deepseek: "deepseek",
  openrouter: "openrouter",
  moonshot: "moonshotai-cn",
  zhipu: "zhipuai",
  dashscope: "alibaba-cn",
};

/** 跨厂商 canonical 兜底表的原生厂商优先级（原生优先，避免转售网关覆盖原生定价）。 */
export const CANONICAL_PROVIDER_PRIORITY: readonly string[] = [
  "anthropic",
  "openai",
  "google",
  "deepseek",
  "moonshotai-cn",
  "zhipuai",
  "minimax-cn",
  "xai",
  "mistral",
  "alibaba-cn",
];

export interface ContextPricingTier {
  aboveInputTokens: number;
  inputPerMillion: number;
  outputPerMillion: number;
  cacheReadPerMillion?: number;
  cacheWritePerMillion?: number;
}

export interface CatalogPricing {
  inputPerMillion: number;
  outputPerMillion: number;
  cacheReadPerMillion?: number;
  cacheWritePerMillion?: number;
  contextTiers?: ContextPricingTier[];
}

export interface CatalogModelSpec {
  displayName: string;
  contextWindow: number;
  maxOutputTokens?: number;
  pricing?: CatalogPricing;
  supportsVision?: boolean;
}

export interface GeneratedCatalog {
  schemaVersion: 1;
  sources: string[];
  presets: Record<string, Record<string, CatalogModelSpec>>;
  canonical: Record<string, CatalogModelSpec>;
}

export interface CatalogOverridesFile {
  presets?: Record<string, Record<string, Partial<CatalogModelSpec>>>;
  canonical?: Record<string, Partial<CatalogModelSpec>>;
}

export interface ModelsDevTier {
  input?: unknown;
  output?: unknown;
  cache_read?: unknown;
  cache_write?: unknown;
  tier?: { type?: unknown; size?: unknown };
}

export interface ModelsDevCost {
  input?: unknown;
  output?: unknown;
  cache_read?: unknown;
  cache_write?: unknown;
  tiers?: unknown;
  context_over_200k?: {
    input?: unknown;
    output?: unknown;
    cache_read?: unknown;
    cache_write?: unknown;
  };
}

export interface ModelsDevModel {
  id?: unknown;
  name?: unknown;
  modalities?: { input?: unknown; output?: unknown };
  limit?: { context?: unknown; output?: unknown };
  cost?: ModelsDevCost;
}

export interface ModelsDevProvider {
  models?: Record<string, ModelsDevModel>;
}

export interface OpenRouterOverride {
  min_prompt_tokens?: unknown;
  prompt?: unknown;
  completion?: unknown;
  input_cache_read?: unknown;
  input_cache_write?: unknown;
}

export interface OpenRouterModel {
  id?: unknown;
  name?: unknown;
  context_length?: unknown;
  architecture?: { input_modalities?: unknown; output_modalities?: unknown };
  top_provider?: { max_completion_tokens?: unknown };
  pricing?: {
    prompt?: unknown;
    completion?: unknown;
    input_cache_read?: unknown;
    input_cache_write?: unknown;
    overrides?: unknown;
  };
}

function roundPrice(raw: number): number {
  return Math.round(raw * 1_000_000) / 1_000_000;
}

function parseNumericInput(raw: unknown): number | undefined {
  if (typeof raw === "number") return Number.isFinite(raw) ? raw : undefined;
  if (typeof raw === "string") {
    const trimmed = raw.trim();
    if (!trimmed) return undefined;
    const parsed = Number(trimmed);
    return Number.isFinite(parsed) ? parsed : undefined;
  }
  return undefined;
}

export function parseFinitePrice(raw: unknown): number | undefined {
  const num = parseNumericInput(raw);
  if (num === undefined || num < 0 || num > MAX_PRICE_PER_MILLION) return undefined;
  return roundPrice(num);
}

export function parseOpenRouterPerMillion(raw: unknown): number | undefined {
  const num = parseNumericInput(raw);
  if (num === undefined || num < 0) return undefined;
  const perMillion = roundPrice(num * 1_000_000);
  return perMillion <= MAX_PRICE_PER_MILLION ? perMillion : undefined;
}

export function parseBoundedInt(raw: unknown, min: number, max: number): number | undefined {
  if (typeof raw !== "number" || !Number.isFinite(raw)) return undefined;
  const intVal = Math.trunc(raw);
  if (intVal !== raw || intVal < min || intVal > max) return undefined;
  return intVal;
}

export function normalizeDisplayName(raw: unknown, fallbackId: string): string {
  if (typeof raw === "string") {
    const trimmed = raw.trim();
    if (trimmed.length > 0 && trimmed.length <= 160) {
      return trimmed;
    }
  }
  return fallbackId;
}

export function hasTextOutputModality(raw: unknown): boolean {
  if (!Array.isArray(raw) || raw.length === 0) return true;
  return raw.some((item) => item === "text");
}

/** 从输入模态数组推断视觉支持三态：含 "image"（大小写不敏感）-> true；非空但不含 -> false；缺失/空 -> undefined（省略）。 */
export function inferSupportsVision(raw: unknown): boolean | undefined {
  if (!Array.isArray(raw)) return undefined;
  const modalities = raw
    .filter((item): item is string => typeof item === "string")
    .map((item) => item.trim().toLowerCase())
    .filter(Boolean);
  if (modalities.length === 0) return undefined;
  return modalities.includes("image");
}

export function dedupeAndSortTiers(tiers: ContextPricingTier[]): ContextPricingTier[] | undefined {
  if (tiers.length === 0) return undefined;
  const byThreshold = new Map<number, ContextPricingTier>();
  for (const tier of tiers) {
    byThreshold.set(tier.aboveInputTokens, tier);
  }
  return [...byThreshold.values()].sort((a, b) => a.aboveInputTokens - b.aboveInputTokens);
}

export function buildPricingTier(
  aboveInputTokens: number,
  inputPerMillion: number,
  outputPerMillion: number,
  cacheReadPerMillion: number | undefined,
  cacheWritePerMillion: number | undefined,
): ContextPricingTier {
  return {
    aboveInputTokens,
    inputPerMillion,
    outputPerMillion,
    ...(cacheReadPerMillion !== undefined ? { cacheReadPerMillion } : {}),
    ...(cacheWritePerMillion !== undefined ? { cacheWritePerMillion } : {}),
  };
}

export function buildCatalogPricing(
  inputPerMillion: number,
  outputPerMillion: number,
  cacheReadPerMillion: number | undefined,
  cacheWritePerMillion: number | undefined,
  contextTiers: ContextPricingTier[] | undefined,
): CatalogPricing {
  return {
    inputPerMillion,
    outputPerMillion,
    ...(cacheReadPerMillion !== undefined ? { cacheReadPerMillion } : {}),
    ...(cacheWritePerMillion !== undefined ? { cacheWritePerMillion } : {}),
    ...(contextTiers ? { contextTiers } : {}),
  };
}

export function isBatchModelId(id: string): boolean {
  return id.toLowerCase().endsWith(":batch");
}

export function sortRecord<T>(record: Record<string, T>): Record<string, T> {
  const out: Record<string, T> = {};
  for (const key of Object.keys(record).sort()) {
    const val = record[key];
    if (val !== undefined) out[key] = val;
  }
  return out;
}
