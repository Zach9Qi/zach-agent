/** 本地模型目录覆写文件的加载、严格校验与稀疏合并逻辑。 */
import { readFileSync } from "node:fs";
import { dirname, resolve } from "node:path";
import { fileURLToPath } from "node:url";

import {
  buildCatalogPricing,
  buildPricingTier,
  type CatalogModelSpec,
  type CatalogOverridesFile,
  type CatalogPricing,
  type ContextPricingTier,
  dedupeAndSortTiers,
  isBatchModelId,
  MAX_CONTEXT_WINDOW,
  MAX_MAX_OUTPUT,
  MIN_CONTEXT_WINDOW,
  MIN_MAX_OUTPUT,
  parseBoundedInt,
  parseFinitePrice,
} from "./model-catalog-schema";

const SCRIPT_DIR = dirname(fileURLToPath(import.meta.url));
export const DEFAULT_OVERRIDES_PATH = resolve(SCRIPT_DIR, "model-catalog-overrides.json");

function parseOptionalOverridePrice(raw: unknown, fieldPath: string): number | undefined {
  if (raw === undefined) return undefined;
  const parsed = parseFinitePrice(raw);
  if (parsed === undefined) {
    throw new Error(`覆写项 ${fieldPath} 无效`);
  }
  return parsed;
}

function validateOverrideTiers(label: string, rawTiers: unknown): ContextPricingTier[] | undefined {
  if (!Array.isArray(rawTiers)) {
    throw new Error(`覆写项 ${label}.pricing.contextTiers 必须为数组`);
  }
  const tiers: ContextPricingTier[] = [];
  const seenThresholds = new Set<number>();
  for (const rawTier of rawTiers) {
    if (!rawTier || typeof rawTier !== "object" || Array.isArray(rawTier)) {
      throw new Error(`覆写项 ${label}.pricing.contextTiers 含非法条目`);
    }
    const tier = rawTier as Record<string, unknown>;
    const aboveInputTokens = parseBoundedInt(tier.aboveInputTokens, 1, MAX_CONTEXT_WINDOW);
    const tierIn = parseFinitePrice(tier.inputPerMillion);
    const tierOut = parseFinitePrice(tier.outputPerMillion);
    if (aboveInputTokens === undefined || tierIn === undefined || tierOut === undefined) {
      throw new Error(`覆写项 ${label}.pricing.contextTiers 阈值或单价无效`);
    }
    if (seenThresholds.has(aboveInputTokens)) {
      throw new Error(`覆写项 ${label}.pricing.contextTiers 存在重复阈值 ${aboveInputTokens}`);
    }
    seenThresholds.add(aboveInputTokens);
    tiers.push(
      buildPricingTier(
        aboveInputTokens,
        tierIn,
        tierOut,
        parseOptionalOverridePrice(tier.cacheReadPerMillion, `${label}.pricing.contextTiers.cacheReadPerMillion`),
        parseOptionalOverridePrice(tier.cacheWritePerMillion, `${label}.pricing.contextTiers.cacheWritePerMillion`),
      ),
    );
  }
  return dedupeAndSortTiers(tiers);
}

function validateOverridePricing(label: string, raw: unknown): CatalogPricing {
  if (!raw || typeof raw !== "object" || Array.isArray(raw)) {
    throw new Error(`覆写项 ${label}.pricing 必须为对象`);
  }
  const src = raw as Record<string, unknown>;
  const input = parseFinitePrice(src.inputPerMillion);
  const output = parseFinitePrice(src.outputPerMillion);
  if (input === undefined || output === undefined) {
    throw new Error(`覆写项 ${label}.pricing 缺少合法的 inputPerMillion/outputPerMillion`);
  }
  const cacheRead = parseOptionalOverridePrice(src.cacheReadPerMillion, `${label}.pricing.cacheReadPerMillion`);
  const cacheWrite = parseOptionalOverridePrice(src.cacheWritePerMillion, `${label}.pricing.cacheWritePerMillion`);
  const normalizedTiers =
    src.contextTiers !== undefined ? validateOverrideTiers(label, src.contextTiers) : undefined;
  return buildCatalogPricing(input, output, cacheRead, cacheWrite, normalizedTiers);
}

function parseOverrideDisplayName(label: string, raw: unknown): string | undefined {
  if (raw === undefined) return undefined;
  if (typeof raw !== "string") {
    throw new Error(`覆写项 ${label}.displayName 必须为非空字符串`);
  }
  const trimmedName = raw.trim();
  if (!trimmedName || trimmedName.length > 160) {
    throw new Error(`覆写项 ${label}.displayName 长度须在 1..160 之间`);
  }
  return trimmedName;
}

function parseOverrideBound(
  label: string,
  field: string,
  raw: unknown,
  min: number,
  max: number,
): number | undefined {
  if (raw === undefined) return undefined;
  const parsed = parseBoundedInt(raw, min, max);
  if (parsed === undefined) {
    throw new Error(`覆写项 ${label}.${field} 须为 ${min}..${max} 整数`);
  }
  return parsed;
}

function parseOverrideSupportsVision(label: string, raw: unknown): boolean | undefined {
  if (raw === undefined) return undefined;
  if (typeof raw !== "boolean") {
    throw new Error(`覆写项 ${label}.supportsVision 必须为布尔值`);
  }
  return raw;
}

export function applyOverrides(
  target: Record<string, CatalogModelSpec>,
  patches: Record<string, Partial<CatalogModelSpec>> | undefined,
  scopeLabel = "catalog",
): void {
  if (!patches) return;
  for (const [rawModelId, rawPatch] of Object.entries(patches)) {
    const modelId = rawModelId.trim();
    const label = `${scopeLabel}/${modelId || rawModelId}`;
    if (!modelId || isBatchModelId(modelId)) {
      throw new Error(`覆写项键名无效：${label}`);
    }
    if (!rawPatch || typeof rawPatch !== "object" || Array.isArray(rawPatch)) {
      throw new Error(`覆写项 ${label} 必须为对象`);
    }
    const patch = rawPatch as Record<string, unknown>;
    const displayName = parseOverrideDisplayName(label, patch.displayName);
    const contextWindow = parseOverrideBound(
      label,
      "contextWindow",
      patch.contextWindow,
      MIN_CONTEXT_WINDOW,
      MAX_CONTEXT_WINDOW,
    );
    const maxOutputTokens = parseOverrideBound(
      label,
      "maxOutputTokens",
      patch.maxOutputTokens,
      MIN_MAX_OUTPUT,
      MAX_MAX_OUTPUT,
    );
    const pricing =
      patch.pricing !== undefined ? validateOverridePricing(label, patch.pricing) : undefined;
    const supportsVision = parseOverrideSupportsVision(label, patch.supportsVision);

    const existing = target[modelId];
    if (existing) {
      target[modelId] = {
        displayName: displayName ?? existing.displayName,
        contextWindow: contextWindow ?? existing.contextWindow,
        ...(maxOutputTokens !== undefined
          ? { maxOutputTokens }
          : existing.maxOutputTokens !== undefined
            ? { maxOutputTokens: existing.maxOutputTokens }
            : {}),
        ...(pricing !== undefined
          ? { pricing }
          : existing.pricing !== undefined
            ? { pricing: existing.pricing }
            : {}),
        ...(supportsVision !== undefined
          ? { supportsVision }
          : existing.supportsVision !== undefined
            ? { supportsVision: existing.supportsVision }
            : {}),
      };
    } else if (contextWindow !== undefined) {
      target[modelId] = {
        displayName: displayName ?? modelId,
        contextWindow,
        ...(maxOutputTokens !== undefined ? { maxOutputTokens } : {}),
        ...(pricing !== undefined ? { pricing } : {}),
        ...(supportsVision !== undefined ? { supportsVision } : {}),
      };
    } else {
      throw new Error(`覆写项 ${label} 指向目录外新模型，必须提供 contextWindow`);
    }
  }
}

function isEnoentError(err: unknown): boolean {
  return (
    typeof err === "object" &&
    err !== null &&
    "code" in err &&
    (err as { code?: unknown }).code === "ENOENT"
  );
}

export function loadOverrides(
  overridesPath: string = DEFAULT_OVERRIDES_PATH,
): CatalogOverridesFile {
  let rawText: string;
  try {
    rawText = readFileSync(overridesPath, "utf-8");
  } catch (err: unknown) {
    if (isEnoentError(err)) {
      return {};
    }
    throw err;
  }
  const parsed = JSON.parse(rawText) as unknown;
  if (!parsed || typeof parsed !== "object" || Array.isArray(parsed)) {
    throw new Error(`覆写文件 ${overridesPath} 根结构必须为 JSON 对象`);
  }
  return parsed as CatalogOverridesFile;
}
