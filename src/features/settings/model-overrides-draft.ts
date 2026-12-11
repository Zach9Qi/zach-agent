import { parseBoundedIntInput } from "@/lib/format";
import type {
  FlatModelPricingDto,
  MetadataSource,
  ModelOverrideDto,
  ModelPricingDto,
  ResolvedModelMetaDto,
} from "@/types/ipc-provider";

export const MAX_MODEL_DISPLAY_NAME_CHARS = 160;
export const MIN_MODEL_CONTEXT_WINDOW = 1_024;
export const MAX_MODEL_CONTEXT_WINDOW = 10_000_000;
export const MIN_MODEL_MAX_OUTPUT_TOKENS = 1;
export const MAX_MODEL_MAX_OUTPUT_TOKENS = 2_000_000;
export const MAX_MODEL_PRICE_PER_MILLION = 100_000;

export interface ModelOverrideDraftInput {
  displayName: string;
  contextWindow: string;
  maxOutputTokens: string;
  inputPerMillion: string;
  outputPerMillion: string;
  cacheReadPerMillion: string;
  cacheWritePerMillion: string;
}

export const EMPTY_MODEL_OVERRIDE_INPUT: ModelOverrideDraftInput = {
  displayName: "",
  contextWindow: "",
  maxOutputTokens: "",
  inputPerMillion: "",
  outputPerMillion: "",
  cacheReadPerMillion: "",
  cacheWritePerMillion: "",
};

export interface EffectiveModelMetaPreview {
  displayName?: string;
  contextWindow?: number;
  contextWindowSource?: MetadataSource;
  maxOutputTokens?: number;
  pricing?: ModelPricingDto;
  pricingSource?: MetadataSource;
  hasOverride: boolean;
  errorMessage: string | null;
}

function hasControlChar(text: string): boolean {
  for (const ch of text) {
    const code = ch.codePointAt(0) ?? 0;
    if (code <= 0x1f || (code >= 0x7f && code <= 0x9f)) {
      return true;
    }
  }
  return false;
}

export function isModelOverrideDraftEmpty(input: ModelOverrideDraftInput | undefined): boolean {
  if (!input) return true;
  return (
    input.displayName === "" &&
    input.contextWindow === "" &&
    input.maxOutputTokens === "" &&
    input.inputPerMillion === "" &&
    input.outputPerMillion === "" &&
    input.cacheReadPerMillion === "" &&
    input.cacheWritePerMillion === ""
  );
}

export function cloneModelOverrides(
  overrides: Readonly<Record<string, ModelOverrideDto>>,
): Record<string, ModelOverrideDto> {
  const out: Record<string, ModelOverrideDto> = {};
  for (const [k, v] of Object.entries(overrides)) {
    out[k] = v.pricing ? { ...v, pricing: { ...v.pricing } } : { ...v };
  }
  return out;
}

export function cloneResolvedModels(
  resolved: Readonly<Record<string, ResolvedModelMetaDto>>,
): Record<string, ResolvedModelMetaDto> {
  const out: Record<string, ResolvedModelMetaDto> = {};
  for (const [k, v] of Object.entries(resolved)) {
    out[k] = v.pricing
      ? {
          ...v,
          pricing: {
            ...v.pricing,
            ...(v.pricing.contextTiers
              ? { contextTiers: v.pricing.contextTiers.map((tier) => ({ ...tier })) }
              : {}),
          },
        }
      : { ...v };
  }
  return out;
}

function formatPriceInputValue(value: number): string {
  if (!Number.isFinite(value) || value < 0) return "";
  if (value === 0) return "0";
  const raw = String(value);
  if (!/[eE]/.test(raw)) return raw;
  const match = /^(\d+)(?:\.(\d+))?[eE]([+-]?\d+)$/.exec(raw);
  if (!match) return raw;
  const intPart = match[1] ?? "0";
  const fracPart = match[2] ?? "";
  const exp = Number(match[3]);
  const digits = `${intPart}${fracPart}`;
  const decimalPos = intPart.length + exp;
  if (decimalPos <= 0) {
    return `0.${"0".repeat(-decimalPos)}${digits}`.replace(/\.?0+$/, "");
  }
  if (decimalPos >= digits.length) {
    return `${digits}${"0".repeat(decimalPos - digits.length)}`;
  }
  return `${digits.slice(0, decimalPos)}.${digits.slice(decimalPos)}`.replace(/\.?0+$/, "");
}

export function toModelOverrideDraftInputs(
  overrides: Readonly<Record<string, ModelOverrideDto>>,
): Record<string, ModelOverrideDraftInput> {
  const out: Record<string, ModelOverrideDraftInput> = {};
  for (const [modelId, entry] of Object.entries(overrides)) {
    const trimmedId = modelId.trim();
    if (!trimmedId) continue;
    const draft: ModelOverrideDraftInput = {
      displayName: entry.displayName ?? "",
      contextWindow: entry.contextWindow !== undefined ? String(entry.contextWindow) : "",
      maxOutputTokens: entry.maxOutputTokens !== undefined ? String(entry.maxOutputTokens) : "",
      inputPerMillion:
        entry.pricing !== undefined ? formatPriceInputValue(entry.pricing.inputPerMillion) : "",
      outputPerMillion:
        entry.pricing !== undefined ? formatPriceInputValue(entry.pricing.outputPerMillion) : "",
      cacheReadPerMillion:
        entry.pricing?.cacheReadPerMillion !== undefined
          ? formatPriceInputValue(entry.pricing.cacheReadPerMillion)
          : "",
      cacheWritePerMillion:
        entry.pricing?.cacheWritePerMillion !== undefined
          ? formatPriceInputValue(entry.pricing.cacheWritePerMillion)
          : "",
    };
    if (!isModelOverrideDraftEmpty(draft)) {
      out[trimmedId] = draft;
    }
  }
  return out;
}

export function parseModelDisplayNameInput(
  raw: string,
): { ok: true; value: string | null } | { ok: false; message: string } {
  if (hasControlChar(raw)) {
    return { ok: false, message: "展示名称不能包含控制字符" };
  }
  const trimmed = raw.trim();
  if (trimmed === "") {
    return { ok: true, value: null };
  }
  if (Array.from(trimmed).length > MAX_MODEL_DISPLAY_NAME_CHARS) {
    return {
      ok: false,
      message: `展示名称不能超过 ${MAX_MODEL_DISPLAY_NAME_CHARS} 个字符`,
    };
  }
  return { ok: true, value: trimmed };
}

export function parseModelContextWindowInput(
  raw: string,
): { ok: true; value: number | null } | { ok: false; message: string } {
  return parseBoundedIntInput(raw, {
    min: MIN_MODEL_CONTEXT_WINDOW,
    max: MAX_MODEL_CONTEXT_WINDOW,
    fieldLabel: "上下文窗口",
    allowEmpty: true,
  });
}

export function parseModelMaxOutputTokensInput(
  raw: string,
): { ok: true; value: number | null } | { ok: false; message: string } {
  return parseBoundedIntInput(raw, {
    min: MIN_MODEL_MAX_OUTPUT_TOKENS,
    max: MAX_MODEL_MAX_OUTPUT_TOKENS,
    fieldLabel: "输出 Token 上限",
    allowEmpty: true,
  });
}

export function parseModelPriceInput(
  raw: string,
  fieldLabel: string,
): { ok: true; value: number | null } | { ok: false; message: string } {
  const trimmed = raw.trim();
  if (trimmed === "") {
    return { ok: true, value: null };
  }
  const errorMessage = `${fieldLabel}须为 0 到 ${MAX_MODEL_PRICE_PER_MILLION} 之间的数字`;
  if (!/^(?:\d+(?:\.\d*)?|\.\d+)$/.test(trimmed)) {
    return { ok: false, message: errorMessage };
  }
  const parsed = Number(trimmed);
  if (!Number.isFinite(parsed) || parsed < 0 || parsed > MAX_MODEL_PRICE_PER_MILLION) {
    return { ok: false, message: errorMessage };
  }
  return { ok: true, value: parsed === 0 ? 0 : parsed };
}

function parsePricingFields(
  input: ModelOverrideDraftInput,
): { ok: true; value: FlatModelPricingDto | null } | { ok: false; message: string } {
  const anyFilled =
    input.inputPerMillion.trim() !== "" ||
    input.outputPerMillion.trim() !== "" ||
    input.cacheReadPerMillion.trim() !== "" ||
    input.cacheWritePerMillion.trim() !== "";
  if (!anyFilled) {
    return { ok: true, value: null };
  }
  if (input.inputPerMillion.trim() === "" || input.outputPerMillion.trim() === "") {
    return { ok: false, message: "填写单价覆写时须同时填写输入单价与输出单价" };
  }
  const inputPrice = parseModelPriceInput(input.inputPerMillion, "输入单价");
  if (!inputPrice.ok) return inputPrice;
  const outputPrice = parseModelPriceInput(input.outputPerMillion, "输出单价");
  if (!outputPrice.ok) return outputPrice;
  const cacheReadPrice = parseModelPriceInput(input.cacheReadPerMillion, "缓存读单价");
  if (!cacheReadPrice.ok) return cacheReadPrice;
  const cacheWritePrice = parseModelPriceInput(input.cacheWritePerMillion, "缓存写单价");
  if (!cacheWritePrice.ok) return cacheWritePrice;

  if (inputPrice.value === null || outputPrice.value === null) {
    return { ok: false, message: "填写单价覆写时须同时填写输入单价与输出单价" };
  }
  const pricing: FlatModelPricingDto = {
    inputPerMillion: inputPrice.value,
    outputPerMillion: outputPrice.value,
    ...(cacheReadPrice.value !== null ? { cacheReadPerMillion: cacheReadPrice.value } : {}),
    ...(cacheWritePrice.value !== null ? { cacheWritePerMillion: cacheWritePrice.value } : {}),
  };
  return { ok: true, value: pricing };
}

export function parseModelOverrideDraftInput(
  input: ModelOverrideDraftInput,
): { ok: true; value: ModelOverrideDto | null } | { ok: false; message: string } {
  const displayName = parseModelDisplayNameInput(input.displayName);
  if (!displayName.ok) return displayName;
  const contextWindow = parseModelContextWindowInput(input.contextWindow);
  if (!contextWindow.ok) return contextWindow;
  const maxOutputTokens = parseModelMaxOutputTokensInput(input.maxOutputTokens);
  if (!maxOutputTokens.ok) return maxOutputTokens;
  const pricing = parsePricingFields(input);
  if (!pricing.ok) return pricing;

  const out: ModelOverrideDto = {
    ...(displayName.value !== null ? { displayName: displayName.value } : {}),
    ...(contextWindow.value !== null ? { contextWindow: contextWindow.value } : {}),
    ...(maxOutputTokens.value !== null ? { maxOutputTokens: maxOutputTokens.value } : {}),
    ...(pricing.value !== null ? { pricing: pricing.value } : {}),
  };
  if (
    out.displayName === undefined &&
    out.contextWindow === undefined &&
    out.maxOutputTokens === undefined &&
    out.pricing === undefined
  ) {
    return { ok: true, value: null };
  }
  return { ok: true, value: out };
}

export function pruneRecordByModels<T>(
  record: Readonly<Record<string, T>>,
  validModels: ReadonlySet<string>,
  cloneValue?: (value: T) => T,
): Record<string, T> {
  const next: Record<string, T> = {};
  for (const [modelId, value] of Object.entries(record)) {
    if (validModels.has(modelId)) {
      next[modelId] = cloneValue ? cloneValue(value) : value;
    }
  }
  return next;
}

export function validateModelOverrideInputs(
  inputs: Readonly<Record<string, ModelOverrideDraftInput>>,
  orderedModelIds: readonly string[],
):
  | { ok: true; value: Record<string, ModelOverrideDto> }
  | { ok: false; modelId: string; message: string } {
  const seen = new Set(orderedModelIds);
  const allIds = [...orderedModelIds];
  for (const extraId of Object.keys(inputs)) {
    if (!seen.has(extraId)) allIds.push(extraId);
  }
  const overrides: Record<string, ModelOverrideDto> = {};
  for (const modelId of allIds) {
    const raw = inputs[modelId];
    if (!raw || isModelOverrideDraftEmpty(raw)) continue;
    const parsed = parseModelOverrideDraftInput(raw);
    if (!parsed.ok) {
      return { ok: false, modelId, message: `模型「${modelId}」的${parsed.message}` };
    }
    const trimmedId = modelId.trim();
    if (parsed.value !== null && trimmedId) {
      overrides[trimmedId] = parsed.value;
    }
  }
  return { ok: true, value: overrides };
}

export function collectValidModelOverrides(
  inputs: Readonly<Record<string, ModelOverrideDraftInput>>,
): Record<string, ModelOverrideDto> {
  const out: Record<string, ModelOverrideDto> = {};
  for (const [modelId, raw] of Object.entries(inputs)) {
    const trimmedId = modelId.trim();
    if (!trimmedId || isModelOverrideDraftEmpty(raw)) continue;
    const parsed = parseModelOverrideDraftInput(raw);
    if (parsed.ok && parsed.value !== null) {
      out[trimmedId] = parsed.value;
    }
  }
  return out;
}

/** 合并草稿覆写与后端已解析元数据，供弹窗模型行实时预览；若原覆写被清空则隐藏旧覆写值避免误导。 */
export function resolveEffectiveModelMeta(
  baseResolved: ResolvedModelMetaDto | undefined,
  baseOverride: ModelOverrideDto | undefined,
  draftInput: ModelOverrideDraftInput | undefined,
): EffectiveModelMetaPreview {
  const input = draftInput ?? EMPTY_MODEL_OVERRIDE_INPUT;
  const displayParsed = parseModelDisplayNameInput(input.displayName);
  const windowParsed = parseModelContextWindowInput(input.contextWindow);
  const maxOutParsed = parseModelMaxOutputTokensInput(input.maxOutputTokens);
  const pricingParsed = parsePricingFields(input);

  const errorMessage = !displayParsed.ok
    ? displayParsed.message
    : !windowParsed.ok
      ? windowParsed.message
      : !maxOutParsed.ok
        ? maxOutParsed.message
        : !pricingParsed.ok
          ? pricingParsed.message
          : null;

  const clearedDisplayName =
    baseOverride?.displayName !== undefined &&
    displayParsed.ok &&
    displayParsed.value === null &&
    baseResolved?.displayName === baseOverride.displayName;
  const displayName =
    displayParsed.ok && displayParsed.value !== null
      ? displayParsed.value
      : clearedDisplayName
        ? undefined
        : baseResolved?.displayName;

  const clearedWindow =
    baseOverride?.contextWindow !== undefined &&
    windowParsed.ok &&
    windowParsed.value === null &&
    baseResolved?.contextWindowSource === "override";
  const contextWindow =
    windowParsed.ok && windowParsed.value !== null
      ? windowParsed.value
      : clearedWindow
        ? undefined
        : baseResolved?.contextWindow;
  const contextWindowSource: MetadataSource | undefined =
    windowParsed.ok && windowParsed.value !== null
      ? "override"
      : clearedWindow
        ? undefined
        : baseResolved?.contextWindowSource;

  const clearedMaxOut =
    baseOverride?.maxOutputTokens !== undefined &&
    maxOutParsed.ok &&
    maxOutParsed.value === null &&
    baseResolved?.maxOutputTokens === baseOverride.maxOutputTokens;
  const maxOutputTokens =
    maxOutParsed.ok && maxOutParsed.value !== null
      ? maxOutParsed.value
      : clearedMaxOut
        ? undefined
        : baseResolved?.maxOutputTokens;

  const clearedPricing =
    baseOverride?.pricing !== undefined &&
    pricingParsed.ok &&
    pricingParsed.value === null &&
    baseResolved?.pricingSource === "override";
  const pricing: ModelPricingDto | undefined =
    pricingParsed.ok && pricingParsed.value !== null
      ? pricingParsed.value
      : clearedPricing
        ? undefined
        : baseResolved?.pricing;
  const pricingSource: MetadataSource | undefined =
    pricingParsed.ok && pricingParsed.value !== null
      ? "override"
      : clearedPricing
        ? undefined
        : baseResolved?.pricingSource;

  return {
    ...(displayName !== undefined ? { displayName } : {}),
    ...(contextWindow !== undefined ? { contextWindow } : {}),
    ...(contextWindowSource !== undefined ? { contextWindowSource } : {}),
    ...(maxOutputTokens !== undefined ? { maxOutputTokens } : {}),
    ...(pricing !== undefined ? { pricing } : {}),
    ...(pricingSource !== undefined ? { pricingSource } : {}),
    hasOverride: !isModelOverrideDraftEmpty(draftInput),
    errorMessage,
  };
}
