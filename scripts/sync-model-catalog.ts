import { mkdirSync, readFileSync, writeFileSync } from "node:fs";
import { dirname, resolve } from "node:path";
import { fileURLToPath } from "node:url";

const MODELS_DEV_URL = "https://models.dev/api.json";
const OPENROUTER_MODELS_URL = "https://openrouter.ai/api/v1/models";

const SCRIPT_DIR = dirname(fileURLToPath(import.meta.url));
const REPO_ROOT = resolve(SCRIPT_DIR, "..");
const OVERRIDES_PATH = resolve(SCRIPT_DIR, "model-catalog-overrides.json");
const OUTPUT_PATH = resolve(
  REPO_ROOT,
  "crates",
  "agent-runtime",
  "data",
  "model-catalog.generated.json",
);

const MAX_PRICE_PER_MILLION = 100_000;
const MIN_CONTEXT_WINDOW = 1_024;
const MAX_CONTEXT_WINDOW = 10_000_000;
const MIN_MAX_OUTPUT = 1;
const MAX_MAX_OUTPUT = 2_000_000;

/** 本项目 7 个官方预设 ID 到 models.dev provider ID 的精确映射。 */
const PRESET_TO_MODELS_DEV: Readonly<Record<string, string>> = {
  anthropic: "anthropic",
  openai: "openai",
  deepseek: "deepseek",
  openrouter: "openrouter",
  moonshot: "moonshotai-cn",
  zhipu: "zhipuai",
  dashscope: "alibaba-cn",
};

/** 跨厂商 canonical 兜底表的原生厂商优先级（原生优先，避免转售网关覆盖原生定价）。 */
const CANONICAL_PROVIDER_PRIORITY: readonly string[] = [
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

interface ContextPricingTier {
  aboveInputTokens: number;
  inputPerMillion: number;
  outputPerMillion: number;
  cacheReadPerMillion?: number;
  cacheWritePerMillion?: number;
}

interface CatalogPricing {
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
}

interface GeneratedCatalog {
  schemaVersion: 1;
  sources: string[];
  presets: Record<string, Record<string, CatalogModelSpec>>;
  canonical: Record<string, CatalogModelSpec>;
}

interface CatalogOverridesFile {
  presets?: Record<string, Record<string, Partial<CatalogModelSpec>>>;
  canonical?: Record<string, Partial<CatalogModelSpec>>;
}

interface ModelsDevTier {
  input?: unknown;
  output?: unknown;
  cache_read?: unknown;
  cache_write?: unknown;
  tier?: { type?: unknown; size?: unknown };
}

interface ModelsDevCost {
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

interface ModelsDevModel {
  id?: unknown;
  name?: unknown;
  modalities?: { output?: unknown };
  limit?: { context?: unknown; output?: unknown };
  cost?: ModelsDevCost;
}

interface ModelsDevProvider {
  models?: Record<string, ModelsDevModel>;
}

interface OpenRouterOverride {
  min_prompt_tokens?: unknown;
  prompt?: unknown;
  completion?: unknown;
  input_cache_read?: unknown;
  input_cache_write?: unknown;
}

interface OpenRouterModel {
  id?: unknown;
  name?: unknown;
  context_length?: unknown;
  architecture?: { output_modalities?: unknown };
  top_provider?: { max_completion_tokens?: unknown };
  pricing?: {
    prompt?: unknown;
    completion?: unknown;
    input_cache_read?: unknown;
    input_cache_write?: unknown;
    overrides?: unknown;
  };
}

interface CliOptions {
  checkOnly: boolean;
  skipOpenRouter: boolean;
  pretty: boolean;
  modelsDevInput?: string;
  openRouterInput?: string;
  overridesInput?: string;
  outputPath: string;
}

function parseCliArgs(argv: readonly string[]): CliOptions {
  const opts: CliOptions = {
    checkOnly: false,
    skipOpenRouter: false,
    pretty: false,
    outputPath: OUTPUT_PATH,
  };
  for (let i = 0; i < argv.length; i += 1) {
    const arg = argv[i];
    if (arg === "--check") {
      opts.checkOnly = true;
    } else if (arg === "--no-openrouter") {
      opts.skipOpenRouter = true;
    } else if (arg === "--pretty") {
      opts.pretty = true;
    } else if (arg === "--input-models-dev" && i + 1 < argv.length) {
      opts.modelsDevInput = argv[++i];
    } else if (arg === "--input-openrouter" && i + 1 < argv.length) {
      opts.openRouterInput = argv[++i];
    } else if (arg === "--overrides" && i + 1 < argv.length) {
      opts.overridesInput = argv[++i];
    } else if (arg === "--output" && i + 1 < argv.length) {
      opts.outputPath = resolve(argv[++i] ?? OUTPUT_PATH);
    } else {
      throw new Error(`未知参数：${arg}`);
    }
  }
  return opts;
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

function parseFinitePrice(raw: unknown): number | undefined {
  const num = parseNumericInput(raw);
  if (num === undefined || num < 0 || num > MAX_PRICE_PER_MILLION) return undefined;
  return roundPrice(num);
}

function parseOpenRouterPerMillion(raw: unknown): number | undefined {
  const num = parseNumericInput(raw);
  if (num === undefined || num < 0) return undefined;
  const perMillion = roundPrice(num * 1_000_000);
  return perMillion <= MAX_PRICE_PER_MILLION ? perMillion : undefined;
}

function parseBoundedInt(raw: unknown, min: number, max: number): number | undefined {
  if (typeof raw !== "number" || !Number.isFinite(raw)) return undefined;
  const intVal = Math.trunc(raw);
  if (intVal !== raw || intVal < min || intVal > max) return undefined;
  return intVal;
}

function normalizeDisplayName(raw: unknown, fallbackId: string): string {
  if (typeof raw === "string") {
    const trimmed = raw.trim();
    if (trimmed.length > 0 && trimmed.length <= 160) {
      return trimmed;
    }
  }
  return fallbackId;
}

function hasTextOutputModality(raw: unknown): boolean {
  if (!Array.isArray(raw) || raw.length === 0) return true;
  return raw.some((item) => item === "text");
}

function dedupeAndSortTiers(tiers: ContextPricingTier[]): ContextPricingTier[] | undefined {
  if (tiers.length === 0) return undefined;
  const byThreshold = new Map<number, ContextPricingTier>();
  for (const tier of tiers) {
    byThreshold.set(tier.aboveInputTokens, tier);
  }
  return [...byThreshold.values()].sort((a, b) => a.aboveInputTokens - b.aboveInputTokens);
}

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
      const tierIn = parseFinitePrice(rawTier.input) ?? input;
      const tierOut = parseFinitePrice(rawTier.output) ?? output;
      const tierCr = parseFinitePrice(rawTier.cache_read);
      const tierCw = parseFinitePrice(rawTier.cache_write);
      tiers.push({
        aboveInputTokens: threshold,
        inputPerMillion: tierIn,
        outputPerMillion: tierOut,
        ...(tierCr !== undefined ? { cacheReadPerMillion: tierCr } : {}),
        ...(tierCw !== undefined ? { cacheWritePerMillion: tierCw } : {}),
      });
    }
  } else if (cost.context_over_200k && typeof cost.context_over_200k === "object") {
    const over = cost.context_over_200k;
    const tierIn = parseFinitePrice(over.input) ?? input;
    const tierOut = parseFinitePrice(over.output) ?? output;
    const tierCr = parseFinitePrice(over.cache_read);
    const tierCw = parseFinitePrice(over.cache_write);
    tiers.push({
      aboveInputTokens: 200_000,
      inputPerMillion: tierIn,
      outputPerMillion: tierOut,
      ...(tierCr !== undefined ? { cacheReadPerMillion: tierCr } : {}),
      ...(tierCw !== undefined ? { cacheWritePerMillion: tierCw } : {}),
    });
  }

  const normalizedTiers = dedupeAndSortTiers(tiers);
  return {
    inputPerMillion: input,
    outputPerMillion: output,
    ...(cacheRead !== undefined ? { cacheReadPerMillion: cacheRead } : {}),
    ...(cacheWrite !== undefined ? { cacheWritePerMillion: cacheWrite } : {}),
    ...(normalizedTiers ? { contextTiers: normalizedTiers } : {}),
  };
}

function convertModelsDevModel(id: string, model: ModelsDevModel): CatalogModelSpec | undefined {
  if (!hasTextOutputModality(model.modalities?.output)) return undefined;
  const contextWindow = parseBoundedInt(
    model.limit?.context,
    MIN_CONTEXT_WINDOW,
    MAX_CONTEXT_WINDOW,
  );
  if (contextWindow === undefined) return undefined;

  const maxOutputTokens = parseBoundedInt(model.limit?.output, MIN_MAX_OUTPUT, MAX_MAX_OUTPUT);
  const pricing = convertModelsDevCost(model.cost);
  return {
    displayName: normalizeDisplayName(model.name, id),
    contextWindow,
    ...(maxOutputTokens !== undefined ? { maxOutputTokens } : {}),
    ...(pricing !== undefined ? { pricing } : {}),
  };
}

function isBatchModelId(id: string): boolean {
  return id.toLowerCase().endsWith(":batch");
}

function convertOpenRouterModel(model: OpenRouterModel): [string, CatalogModelSpec] | undefined {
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

  let pricing: CatalogPricing | undefined;
  const p = model.pricing;
  if (p && typeof p === "object") {
    const input = parseOpenRouterPerMillion(p.prompt);
    const output = parseOpenRouterPerMillion(p.completion);
    if (input !== undefined && output !== undefined) {
      const cacheRead = parseOpenRouterPerMillion(p.input_cache_read);
      const cacheWrite = parseOpenRouterPerMillion(p.input_cache_write);
      const tiers: ContextPricingTier[] = [];
      if (Array.isArray(p.overrides)) {
        for (const ov of p.overrides as OpenRouterOverride[]) {
          if (!ov || typeof ov !== "object") continue;
          const threshold = parseBoundedInt(ov.min_prompt_tokens, 1, MAX_CONTEXT_WINDOW);
          if (threshold === undefined) continue;
          const tierIn = parseOpenRouterPerMillion(ov.prompt) ?? input;
          const tierOut = parseOpenRouterPerMillion(ov.completion) ?? output;
          const tierCr = parseOpenRouterPerMillion(ov.input_cache_read);
          const tierCw = parseOpenRouterPerMillion(ov.input_cache_write);
          tiers.push({
            aboveInputTokens: threshold,
            inputPerMillion: tierIn,
            outputPerMillion: tierOut,
            ...(tierCr !== undefined ? { cacheReadPerMillion: tierCr } : {}),
            ...(tierCw !== undefined ? { cacheWritePerMillion: tierCw } : {}),
          });
        }
      }
      const normalizedTiers = dedupeAndSortTiers(tiers);
      pricing = {
        inputPerMillion: input,
        outputPerMillion: output,
        ...(cacheRead !== undefined ? { cacheReadPerMillion: cacheRead } : {}),
        ...(cacheWrite !== undefined ? { cacheWritePerMillion: cacheWrite } : {}),
        ...(normalizedTiers ? { contextTiers: normalizedTiers } : {}),
      };
    }
  }

  return [
    id,
    {
      displayName: normalizeDisplayName(model.name, id),
      contextWindow,
      ...(maxOutputTokens !== undefined ? { maxOutputTokens } : {}),
      ...(pricing !== undefined ? { pricing } : {}),
    },
  ];
}

function sortRecord<T>(record: Record<string, T>): Record<string, T> {
  const out: Record<string, T> = {};
  for (const key of Object.keys(record).sort()) {
    const val = record[key];
    if (val !== undefined) out[key] = val;
  }
  return out;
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
  let cacheRead: number | undefined;
  if (src.cacheReadPerMillion !== undefined) {
    cacheRead = parseFinitePrice(src.cacheReadPerMillion);
    if (cacheRead === undefined) {
      throw new Error(`覆写项 ${label}.pricing.cacheReadPerMillion 无效`);
    }
  }
  let cacheWrite: number | undefined;
  if (src.cacheWritePerMillion !== undefined) {
    cacheWrite = parseFinitePrice(src.cacheWritePerMillion);
    if (cacheWrite === undefined) {
      throw new Error(`覆写项 ${label}.pricing.cacheWritePerMillion 无效`);
    }
  }
  let normalizedTiers: ContextPricingTier[] | undefined;
  if (src.contextTiers !== undefined) {
    if (!Array.isArray(src.contextTiers)) {
      throw new Error(`覆写项 ${label}.pricing.contextTiers 必须为数组`);
    }
    const tiers: ContextPricingTier[] = [];
    const seenThresholds = new Set<number>();
    for (const rawTier of src.contextTiers) {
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
      let tierCr: number | undefined;
      if (tier.cacheReadPerMillion !== undefined) {
        tierCr = parseFinitePrice(tier.cacheReadPerMillion);
        if (tierCr === undefined) {
          throw new Error(`覆写项 ${label}.pricing.contextTiers.cacheReadPerMillion 无效`);
        }
      }
      let tierCw: number | undefined;
      if (tier.cacheWritePerMillion !== undefined) {
        tierCw = parseFinitePrice(tier.cacheWritePerMillion);
        if (tierCw === undefined) {
          throw new Error(`覆写项 ${label}.pricing.contextTiers.cacheWritePerMillion 无效`);
        }
      }
      tiers.push({
        aboveInputTokens,
        inputPerMillion: tierIn,
        outputPerMillion: tierOut,
        ...(tierCr !== undefined ? { cacheReadPerMillion: tierCr } : {}),
        ...(tierCw !== undefined ? { cacheWritePerMillion: tierCw } : {}),
      });
    }
    normalizedTiers = dedupeAndSortTiers(tiers);
  }
  return {
    inputPerMillion: input,
    outputPerMillion: output,
    ...(cacheRead !== undefined ? { cacheReadPerMillion: cacheRead } : {}),
    ...(cacheWrite !== undefined ? { cacheWritePerMillion: cacheWrite } : {}),
    ...(normalizedTiers ? { contextTiers: normalizedTiers } : {}),
  };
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
    let displayName: string | undefined;
    if (patch.displayName !== undefined) {
      if (typeof patch.displayName !== "string") {
        throw new Error(`覆写项 ${label}.displayName 必须为非空字符串`);
      }
      const trimmedName = patch.displayName.trim();
      if (!trimmedName || trimmedName.length > 160) {
        throw new Error(`覆写项 ${label}.displayName 长度须在 1..160 之间`);
      }
      displayName = trimmedName;
    }
    let contextWindow: number | undefined;
    if (patch.contextWindow !== undefined) {
      contextWindow = parseBoundedInt(
        patch.contextWindow,
        MIN_CONTEXT_WINDOW,
        MAX_CONTEXT_WINDOW,
      );
      if (contextWindow === undefined) {
        throw new Error(
          `覆写项 ${label}.contextWindow 须为 ${MIN_CONTEXT_WINDOW}..${MAX_CONTEXT_WINDOW} 整数`,
        );
      }
    }
    let maxOutputTokens: number | undefined;
    if (patch.maxOutputTokens !== undefined) {
      maxOutputTokens = parseBoundedInt(patch.maxOutputTokens, MIN_MAX_OUTPUT, MAX_MAX_OUTPUT);
      if (maxOutputTokens === undefined) {
        throw new Error(
          `覆写项 ${label}.maxOutputTokens 须为 ${MIN_MAX_OUTPUT}..${MAX_MAX_OUTPUT} 整数`,
        );
      }
    }
    const pricing =
      patch.pricing !== undefined ? validateOverridePricing(label, patch.pricing) : undefined;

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
      };
    } else if (contextWindow !== undefined) {
      target[modelId] = {
        displayName: displayName ?? modelId,
        contextWindow,
        ...(maxOutputTokens !== undefined ? { maxOutputTokens } : {}),
        ...(pricing !== undefined ? { pricing } : {}),
      };
    } else {
      throw new Error(`覆写项 ${label} 指向目录外新模型，必须提供 contextWindow`);
    }
  }
}

async function loadJsonSource(url: string, localPath: string | undefined): Promise<unknown> {
  if (localPath) {
    return JSON.parse(readFileSync(resolve(localPath), "utf-8")) as unknown;
  }
  const resp = await fetch(url, {
    headers: { "User-Agent": "zach-agent-catalog-sync/1.0" },
  });
  if (!resp.ok) {
    throw new Error(`拉取 ${url} 失败：HTTP ${resp.status}`);
  }
  return (await resp.json()) as unknown;
}

function isEnoentError(err: unknown): boolean {
  return (
    typeof err === "object" &&
    err !== null &&
    "code" in err &&
    (err as { code?: unknown }).code === "ENOENT"
  );
}

export function loadOverrides(overridesPath: string = OVERRIDES_PATH): CatalogOverridesFile {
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

export function buildCatalog(
  modelsDevRaw: Record<string, ModelsDevProvider>,
  openRouterModels: readonly OpenRouterModel[],
  overrides: CatalogOverridesFile,
): GeneratedCatalog {
  const presets: Record<string, Record<string, CatalogModelSpec>> = {};
  for (const [presetId, mdProviderId] of Object.entries(PRESET_TO_MODELS_DEV)) {
    const provider = modelsDevRaw[mdProviderId];
    const bucket: Record<string, CatalogModelSpec> = {};
    if (provider?.models) {
      for (const [rawId, model] of Object.entries(provider.models)) {
        const id = rawId.trim();
        if (!id || isBatchModelId(id)) continue;
        const converted = convertModelsDevModel(id, model);
        if (converted) bucket[id] = converted;
      }
    }
    if (presetId === "openrouter") {
      for (const orModel of openRouterModels) {
        const converted = convertOpenRouterModel(orModel);
        if (converted && !(converted[0] in bucket)) {
          bucket[converted[0]] = converted[1];
        }
      }
    }
    applyOverrides(bucket, overrides.presets?.[presetId], `presets.${presetId}`);
    presets[presetId] = sortRecord(bucket);
  }

  const canonical: Record<string, CatalogModelSpec> = {};
  for (const mdProviderId of CANONICAL_PROVIDER_PRIORITY) {
    const provider = modelsDevRaw[mdProviderId];
    if (!provider?.models) continue;
    for (const [rawId, model] of Object.entries(provider.models)) {
      const id = rawId.trim();
      const key = id.toLowerCase();
      // 跳过带厂商命名空间前缀或 :batch 异步批处理后缀的条目，确保 canonical 只由原生在线短名建索引。
      if (!key || key.includes("/") || isBatchModelId(key) || key in canonical) continue;
      const converted = convertModelsDevModel(id, model);
      if (converted) canonical[key] = converted;
    }
  }
  applyOverrides(canonical, overrides.canonical, "canonical");

  const sources = openRouterModels.length > 0 ? ["models.dev", "openrouter"] : ["models.dev"];
  return {
    schemaVersion: 1,
    sources,
    presets: sortRecord(presets),
    canonical: sortRecord(canonical),
  };
}

export async function runCli(argv: readonly string[]): Promise<number> {
  const opts = parseCliArgs(argv);
  const modelsDevData = (await loadJsonSource(
    MODELS_DEV_URL,
    opts.modelsDevInput,
  )) as Record<string, ModelsDevProvider>;

  let openRouterList: OpenRouterModel[] = [];
  if (!opts.skipOpenRouter) {
    const orPayload = (await loadJsonSource(
      OPENROUTER_MODELS_URL,
      opts.openRouterInput,
    )) as { data?: OpenRouterModel[] };
    openRouterList = Array.isArray(orPayload.data) ? orPayload.data : [];
  }

  const overridesPath = opts.overridesInput ? resolve(opts.overridesInput) : OVERRIDES_PATH;
  const catalog = buildCatalog(modelsDevData, openRouterList, loadOverrides(overridesPath));
  const serialized = opts.pretty
    ? `${JSON.stringify(catalog, null, 2)}\n`
    : `${JSON.stringify(catalog)}\n`;

  if (opts.checkOnly) {
    const existing = readFileSync(opts.outputPath, "utf-8");
    if (existing !== serialized) {
      process.stderr.write(
        `模型目录已过时，请运行 bun run catalog:sync 更新 ${opts.outputPath}\n`,
      );
      return 1;
    }
    process.stdout.write("模型目录校验一致。\n");
    return 0;
  }

  mkdirSync(dirname(opts.outputPath), { recursive: true });
  writeFileSync(opts.outputPath, serialized, "utf-8");

  const presetTotal = Object.values(catalog.presets).reduce(
    (sum, bucket) => sum + Object.keys(bucket).length,
    0,
  );
  const canonicalTotal = Object.keys(catalog.canonical).length;
  const bytes = Buffer.byteLength(serialized, "utf-8");
  process.stdout.write(
    `已生成 ${opts.outputPath}：presets=${presetTotal} 模型，canonical=${canonicalTotal} 模型，体积=${bytes} 字节。\n`,
  );
  return 0;
}

function isDirectEntry(): boolean {
  const entry = process.argv[1];
  if (!entry) return false;
  return resolve(entry) === fileURLToPath(import.meta.url);
}

if (isDirectEntry()) {
  runCli(process.argv.slice(2))
    .then((code) => {
      if (code !== 0) process.exitCode = code;
    })
    .catch((err: unknown) => {
      const msg = err instanceof Error ? err.message : String(err);
      process.stderr.write(`同步模型目录失败：${msg}\n`);
      process.exitCode = 1;
    });
}
