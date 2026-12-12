// Provider 连接参数、更新安全边界、maxOutputTokens 与 modelOverrides 校验（对齐 provider_config.rs / model_overrides.rs / profile_ops.rs）。

import type { IpcError } from "../../types/ipc-common";
import type {
  CustomConnectionDto,
  FlatModelPricingDto,
  ModelOverrideDto,
  ProtocolKind,
  ProviderPresetDto,
  ProviderProfileDto,
  ResolvedModelMetaDto,
  SaveProviderProfileInput,
} from "../../types/ipc-provider";
import {
  extractNormalizedOrigin,
  hasControlChar,
  invalidInput,
  validateBaseUrl,
} from "./defaults";

const MAX_MODEL_ID_CHARS = 128;
const MAX_MODEL_DISPLAY_NAME_CHARS = 160;
const MIN_PROFILE_MAX_OUTPUT_TOKENS = 1;
const MAX_PROFILE_MAX_OUTPUT_TOKENS = 1_000_000;
const MIN_MODEL_CONTEXT_WINDOW = 1_024;
const MAX_MODEL_CONTEXT_WINDOW = 10_000_000;
const MIN_MODEL_MAX_OUTPUT_TOKENS = 1;
const MAX_MODEL_MAX_OUTPUT_TOKENS = 2_000_000;
const MAX_MODEL_PRICE_PER_MILLION = 100_000;

const ALLOWED_OVERRIDE_KEYS: ReadonlySet<string> = new Set([
  "displayName",
  "contextWindow",
  "maxOutputTokens",
  "pricing",
]);

const ALLOWED_FLAT_PRICING_KEYS: ReadonlySet<string> = new Set([
  "inputPerMillion",
  "outputPerMillion",
  "cacheReadPerMillion",
  "cacheWritePerMillion",
]);

export interface ResolvedProviderConnection {
  protocol: ProtocolKind;
  baseUrl: string;
  supportsModelListing: boolean;
}

function validateCustomConnection(
  custom: CustomConnectionDto,
): { ok: true; value: CustomConnectionDto } | { ok: false; error: IpcError } {
  const urlErr = validateBaseUrl(custom.baseUrl);
  if (urlErr) return { ok: false, error: urlErr };
  if (custom.protocol === "anthropic_messages" && custom.includeUsage !== undefined) {
    return {
      ok: false,
      error: invalidInput("anthropic_messages 自定义连接不能传入 includeUsage"),
    };
  }
  if (custom.protocol === "openai_chat_completions" && custom.authMode !== undefined) {
    return {
      ok: false,
      error: invalidInput("openai_chat_completions 自定义连接不能传入 authMode"),
    };
  }
  if (
    custom.protocol === "openai_responses" &&
    (custom.authMode !== undefined || custom.includeUsage !== undefined)
  ) {
    return {
      ok: false,
      error: invalidInput("openai_responses 自定义连接不能传入 authMode 或 includeUsage"),
    };
  }
  return {
    ok: true,
    value: {
      ...custom,
      baseUrl: custom.baseUrl.trim().replace(/\/+$/, ""),
    },
  };
}

export function resolveProviderConnection(
  presets: readonly ProviderPresetDto[],
  preset: SaveProviderProfileInput["preset"],
  custom: SaveProviderProfileInput["custom"],
): { ok: true; value: ResolvedProviderConnection } | { ok: false; error: IpcError } {
  if (preset === "custom") {
    if (!custom) {
      return { ok: false, error: invalidInput("preset 为 custom 时必须提供 custom 连接配置") };
    }
    const validated = validateCustomConnection(custom);
    if (!validated.ok) return validated;
    return {
      ok: true,
      value: {
        protocol: validated.value.protocol,
        baseUrl: validated.value.baseUrl,
        supportsModelListing: true,
      },
    };
  }
  if (custom !== undefined) {
    return { ok: false, error: invalidInput("使用内置服务商预设时不能传入 custom 连接配置") };
  }
  const matchedPreset = presets.find((p) => p.id === preset);
  if (!matchedPreset) {
    return { ok: false, error: invalidInput(`未知的服务商预设：${preset}`) };
  }
  return {
    ok: true,
    value: {
      protocol: matchedPreset.protocol,
      baseUrl: matchedPreset.baseUrl,
      supportsModelListing: matchedPreset.supportsModelListing,
    },
  };
}

/** 对齐 `provider_config.rs#validate_max_output_tokens_for_protocol`。 */
export function validateMaxOutputTokensForProtocol(
  protocol: ProtocolKind,
  raw: number | null | undefined,
): { ok: true; value: number | null } | { ok: false; error: IpcError } {
  if (raw === undefined || raw === null) {
    return { ok: true, value: null };
  }
  if (protocol !== "anthropic_messages") {
    return {
      ok: false,
      error: invalidInput("仅 anthropic_messages 协议允许设置最大输出 Token"),
    };
  }
  if (
    typeof raw !== "number" ||
    !Number.isInteger(raw) ||
    raw < MIN_PROFILE_MAX_OUTPUT_TOKENS ||
    raw > MAX_PROFILE_MAX_OUTPUT_TOKENS
  ) {
    return {
      ok: false,
      error: invalidInput(
        `最大输出 Token 须在 ${MIN_PROFILE_MAX_OUTPUT_TOKENS} 到 ${MAX_PROFILE_MAX_OUTPUT_TOKENS} 之间，当前为 ${String(raw)}`,
      ),
    };
  }
  return { ok: true, value: raw };
}

/** 对齐 `profile_ops.rs#validate_profile_update_boundary`（ADR-0021 第 6 节）。 */
export function validateProfileUpdateBoundary(
  existing: ProviderProfileDto,
  nextPreset: SaveProviderProfileInput["preset"],
  nextBaseUrl: string,
  hasNewApiKey: boolean,
  clearApiKey: boolean,
): IpcError | null {
  if (existing.preset !== nextPreset) {
    return invalidInput("已有连接配置不允许变更服务商预设，请新建连接配置");
  }
  if (existing.preset === "custom") {
    const existingUrl = existing.custom?.baseUrl ?? existing.baseUrl;
    const prevOrigin = extractNormalizedOrigin(existingUrl);
    if (!prevOrigin.ok) return prevOrigin.error;
    const nextOrigin = extractNormalizedOrigin(nextBaseUrl);
    if (!nextOrigin.ok) return nextOrigin.error;
    if (prevOrigin.value !== nextOrigin.value && !hasNewApiKey && !clearApiKey) {
      return invalidInput(
        "自定义连接修改协议、主机或端口后须重新输入 API 密钥或显式清除既有密钥，不允许跨源复用已存密钥",
      );
    }
  }
  return null;
}

function validatePriceValue(
  model: string,
  field: string,
  value: unknown,
): { ok: true; value: number } | { ok: false; error: IpcError } {
  if (
    typeof value !== "number" ||
    !Number.isFinite(value) ||
    value < 0 ||
    value > MAX_MODEL_PRICE_PER_MILLION
  ) {
    return {
      ok: false,
      error: invalidInput(
        `模型 \`${model}\` 的 ${field} 单价须在 0 到 ${MAX_MODEL_PRICE_PER_MILLION} 之间，当前为 ${String(value)}`,
      ),
    };
  }
  return { ok: true, value: value === 0 ? 0 : value };
}

function validateFlatPricing(
  model: string,
  raw: FlatModelPricingDto,
): { ok: true; value: FlatModelPricingDto } | { ok: false; error: IpcError } {
  if (typeof raw !== "object" || raw === null || Array.isArray(raw)) {
    return { ok: false, error: invalidInput(`模型 \`${model}\` 的单价配置无效`) };
  }
  // 对齐 FlatModelPricingDto 的 #[serde(deny_unknown_fields)]（ADR-0027 仅接受 4 项平面单价，拒绝 contextTiers 等未知字段）。
  for (const key of Object.keys(raw)) {
    if (!ALLOWED_FLAT_PRICING_KEYS.has(key)) {
      return {
        ok: false,
        error: invalidInput(`模型 \`${model}\` 的单价覆写包含不允许的字段 \`${key}\``),
      };
    }
  }
  const inputRes = validatePriceValue(model, "inputPerMillion", raw.inputPerMillion);
  if (!inputRes.ok) return inputRes;
  const outputRes = validatePriceValue(model, "outputPerMillion", raw.outputPerMillion);
  if (!outputRes.ok) return outputRes;

  let cacheRead: number | undefined;
  if (raw.cacheReadPerMillion !== undefined) {
    const r = validatePriceValue(model, "cacheReadPerMillion", raw.cacheReadPerMillion);
    if (!r.ok) return r;
    cacheRead = r.value;
  }
  let cacheWrite: number | undefined;
  if (raw.cacheWritePerMillion !== undefined) {
    const r = validatePriceValue(model, "cacheWritePerMillion", raw.cacheWritePerMillion);
    if (!r.ok) return r;
    cacheWrite = r.value;
  }
  return {
    ok: true,
    value: {
      inputPerMillion: inputRes.value,
      outputPerMillion: outputRes.value,
      ...(cacheRead !== undefined ? { cacheReadPerMillion: cacheRead } : {}),
      ...(cacheWrite !== undefined ? { cacheWritePerMillion: cacheWrite } : {}),
    },
  };
}

/** 对齐 `crates/agent-runtime/src/model_overrides.rs#validate_model_override_dtos`。 */
export function validateModelOverrides(
  raw: Record<string, ModelOverrideDto> | undefined,
): { ok: true; value: Record<string, ModelOverrideDto> } | { ok: false; error: IpcError } {
  const out: Record<string, ModelOverrideDto> = {};
  if (!raw) return { ok: true, value: out };
  const seenKeys = new Set<string>();
  for (const [rawModel, entry] of Object.entries(raw)) {
    const model = rawModel.trim();
    if (!model || hasControlChar(model) || Array.from(model).length > MAX_MODEL_ID_CHARS) {
      return { ok: false, error: invalidInput("模型名不能为空、包含控制字符或超过 128 字符") };
    }
    if (seenKeys.has(model)) {
      return { ok: false, error: invalidInput(`模型 \`${model}\` 的覆写配置存在重复键`) };
    }
    seenKeys.add(model);
    if (typeof entry !== "object" || entry === null || Array.isArray(entry)) {
      return { ok: false, error: invalidInput(`模型 \`${model}\` 的覆写配置格式无效`) };
    }
    for (const key of Object.keys(entry)) {
      if (!ALLOWED_OVERRIDE_KEYS.has(key)) {
        return {
          ok: false,
          error: invalidInput(`模型 \`${model}\` 的覆写配置包含未知字段 \`${key}\``),
        };
      }
    }

    const normalized: ModelOverrideDto = {};
    if (entry.displayName !== undefined) {
      const trimmedName = entry.displayName.trim();
      if (
        !trimmedName ||
        hasControlChar(entry.displayName) ||
        Array.from(trimmedName).length > MAX_MODEL_DISPLAY_NAME_CHARS
      ) {
        return { ok: false, error: invalidInput(`模型 \`${model}\` 的展示名称无效`) };
      }
      normalized.displayName = trimmedName;
    }
    if (entry.contextWindow !== undefined) {
      const w = entry.contextWindow;
      if (!Number.isInteger(w) || w < MIN_MODEL_CONTEXT_WINDOW || w > MAX_MODEL_CONTEXT_WINDOW) {
        return {
          ok: false,
          error: invalidInput(
            `模型 \`${model}\` 的上下文窗口须在 ${MIN_MODEL_CONTEXT_WINDOW} 到 ${MAX_MODEL_CONTEXT_WINDOW} 之间，当前为 ${String(w)}`,
          ),
        };
      }
      normalized.contextWindow = w;
    }
    if (entry.maxOutputTokens !== undefined) {
      const m = entry.maxOutputTokens;
      if (
        !Number.isInteger(m) ||
        m < MIN_MODEL_MAX_OUTPUT_TOKENS ||
        m > MAX_MODEL_MAX_OUTPUT_TOKENS
      ) {
        return {
          ok: false,
          error: invalidInput(`模型 \`${model}\` 的最大输出 Token 越界：${String(m)}`),
        };
      }
      normalized.maxOutputTokens = m;
    }
    if (entry.pricing !== undefined) {
      const pricingRes = validateFlatPricing(model, entry.pricing);
      if (!pricingRes.ok) return pricingRes;
      normalized.pricing = pricingRes.value;
    }
    if (
      normalized.displayName !== undefined ||
      normalized.contextWindow !== undefined ||
      normalized.maxOutputTokens !== undefined ||
      normalized.pricing !== undefined
    ) {
      Object.defineProperty(out, model, {
        value: normalized,
        enumerable: true,
        writable: true,
        configurable: true,
      });
    }
  }
  return { ok: true, value: out };
}

export function reconcileMockResolvedModels(
  availableModels: readonly string[],
  overrides: Readonly<Record<string, ModelOverrideDto>>,
  existingResolved: Readonly<Record<string, ResolvedModelMetaDto>> | undefined,
  existingOverrides: Readonly<Record<string, ModelOverrideDto>> | undefined,
): Record<string, ResolvedModelMetaDto> {
  const out: Record<string, ResolvedModelMetaDto> = {};
  const seen = new Set<string>();
  for (const modelId of availableModels) {
    if (seen.has(modelId)) continue;
    seen.add(modelId);
    const prev =
      existingResolved && Object.hasOwn(existingResolved, modelId)
        ? existingResolved[modelId]
        : undefined;
    const prevOv =
      existingOverrides && Object.hasOwn(existingOverrides, modelId)
        ? existingOverrides[modelId]
        : undefined;
    const ov = Object.hasOwn(overrides, modelId) ? overrides[modelId] : undefined;
    const preservedPrevWindow =
      prev !== undefined &&
      (prevOv?.contextWindow === undefined || prev.contextWindow !== prevOv.contextWindow)
        ? prev.contextWindow
        : undefined;
    const prevPricingWasOverride =
      prev?.pricing !== undefined &&
      prevOv?.pricing !== undefined &&
      !prev.pricing.contextTiers?.length &&
      prev.pricing.inputPerMillion === prevOv.pricing.inputPerMillion &&
      prev.pricing.outputPerMillion === prevOv.pricing.outputPerMillion &&
      prev.pricing.cacheReadPerMillion === prevOv.pricing.cacheReadPerMillion &&
      prev.pricing.cacheWritePerMillion === prevOv.pricing.cacheWritePerMillion;
    const preservedPrevPricing =
      prev?.pricing && !prevPricingWasOverride
        ? {
            ...prev.pricing,
            ...(prev.pricing.contextTiers
              ? { contextTiers: prev.pricing.contextTiers.map((t) => ({ ...t })) }
              : {}),
          }
        : undefined;
    const preservedDisplayName =
      prev?.displayName !== undefined && prev.displayName !== prevOv?.displayName
        ? prev.displayName
        : undefined;
    const preservedMaxOutput =
      prev?.maxOutputTokens !== undefined && prev.maxOutputTokens !== prevOv?.maxOutputTokens
        ? prev.maxOutputTokens
        : undefined;
    if (
      !ov &&
      preservedPrevWindow === undefined &&
      !preservedPrevPricing &&
      preservedDisplayName === undefined &&
      preservedMaxOutput === undefined
    ) {
      continue;
    }
    const displayName = ov?.displayName ?? preservedDisplayName;
    const maxOutputTokens = ov?.maxOutputTokens ?? preservedMaxOutput;
    const contextWindow = ov?.contextWindow ?? preservedPrevWindow ?? 200_000;
    const pricing = ov?.pricing ? { ...ov.pricing } : preservedPrevPricing;
    out[modelId] = {
      ...(displayName !== undefined ? { displayName } : {}),
      contextWindow,
      ...(maxOutputTokens !== undefined ? { maxOutputTokens } : {}),
      ...(pricing !== undefined ? { pricing } : {}),
    };
  }
  return out;
}
