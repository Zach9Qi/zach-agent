import { parseBoundedIntInput } from "@/lib/format";
import type { ModelOverrideDto } from "@/types/ipc-provider";

const MIN_MODEL_CONTEXT_WINDOW = 1_024;
const MAX_MODEL_CONTEXT_WINDOW = 10_000_000;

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

export function formatExactTokenCount(tokens: number): string {
  return String(Math.max(0, Math.round(tokens))).replace(/\B(?=(\d{3})+(?!\d))/g, ",");
}

export function formatContextWindowCompact(tokens: number): string {
  if (tokens >= 1_000_000) {
    const m = tokens / 1_000_000;
    if (tokens % 1_000_000 === 0) return `${m}M`;
    const rounded = Math.round(m * 10) / 10;
    return `${Number.isInteger(rounded) ? String(rounded) : rounded.toFixed(1)}M`;
  }
  const k = tokens / 1_000;
  if (tokens % 1_000 === 0) return `${k}k`;
  const rounded = Math.round(k * 10) / 10;
  if (rounded >= 1000) return "1M";
  if (rounded >= 100 || Number.isInteger(rounded)) return `${Math.round(rounded)}k`;
  return `${rounded.toFixed(1)}k`;
}

export function toModelContextWindowInputs(
  overrides: Readonly<Record<string, ModelOverrideDto>>,
): Record<string, string> {
  const out: Record<string, string> = {};
  for (const [modelId, entry] of Object.entries(overrides)) {
    const trimmed = modelId.trim();
    if (trimmed && entry.contextWindow !== undefined) {
      out[trimmed] = String(entry.contextWindow);
    }
  }
  return out;
}

export function pruneModelOverrides(
  overrides: Readonly<Record<string, ModelOverrideDto>>,
  validModels: ReadonlySet<string>,
): Record<string, ModelOverrideDto> {
  const next: Record<string, ModelOverrideDto> = {};
  for (const [modelId, entry] of Object.entries(overrides)) {
    if (validModels.has(modelId)) {
      next[modelId] = entry.pricing ? { ...entry, pricing: { ...entry.pricing } } : { ...entry };
    }
  }
  return next;
}

/** 合并已存单模型覆写与当前表单上下文窗口，保留 displayName/maxOutputTokens/pricing 且剔除空条目。 */
export function mergeModelOverridesWithContextWindows(
  baseOverrides: Readonly<Record<string, ModelOverrideDto>>,
  contextWindows: Readonly<Record<string, number>>,
): Record<string, ModelOverrideDto> {
  const normalizedBase = new Map<string, ModelOverrideDto>();
  for (const [rawId, entry] of Object.entries(baseOverrides)) {
    const trimmedId = rawId.trim();
    if (trimmedId) normalizedBase.set(trimmedId, entry);
  }
  const normalizedWindows = new Map<string, number>();
  for (const [rawId, windowTokens] of Object.entries(contextWindows)) {
    const trimmedId = rawId.trim();
    if (trimmedId) normalizedWindows.set(trimmedId, windowTokens);
  }
  const allIds = new Set<string>([...normalizedBase.keys(), ...normalizedWindows.keys()]);
  const out: Record<string, ModelOverrideDto> = {};
  for (const modelId of allIds) {
    const base = normalizedBase.get(modelId);
    const windowTokens = normalizedWindows.get(modelId);
    const next: ModelOverrideDto = {};
    if (base?.displayName !== undefined) next.displayName = base.displayName;
    if (windowTokens !== undefined) next.contextWindow = windowTokens;
    if (base?.maxOutputTokens !== undefined) next.maxOutputTokens = base.maxOutputTokens;
    if (base?.pricing !== undefined) next.pricing = { ...base.pricing };
    if (
      next.displayName !== undefined ||
      next.contextWindow !== undefined ||
      next.maxOutputTokens !== undefined ||
      next.pricing !== undefined
    ) {
      out[modelId] = next;
    }
  }
  return out;
}

export function pruneModelContextWindowInputs(
  inputs: Readonly<Record<string, string>>,
  validModels: ReadonlySet<string>,
): Record<string, string> {
  const next: Record<string, string> = {};
  for (const [modelId, value] of Object.entries(inputs)) {
    if (validModels.has(modelId)) next[modelId] = value;
  }
  return next;
}

export function validateModelContextWindowInputs(
  inputs: Readonly<Record<string, string>>,
  orderedModelIds: readonly string[],
): { ok: true; value: Record<string, number> } | { ok: false; modelId: string; message: string } {
  const seen = new Set(orderedModelIds);
  const allIds = [...orderedModelIds];
  for (const extraId of Object.keys(inputs)) {
    if (!seen.has(extraId)) allIds.push(extraId);
  }
  const windows: Record<string, number> = {};
  for (const modelId of allIds) {
    const raw = inputs[modelId];
    if (raw === undefined) continue;
    const parsed = parseModelContextWindowInput(raw);
    if (!parsed.ok) {
      return { ok: false, modelId, message: `模型「${modelId}」的${parsed.message}` };
    }
    const trimmedId = modelId.trim();
    if (parsed.value !== null && trimmedId) windows[trimmedId] = parsed.value;
  }
  return { ok: true, value: windows };
}

export function collectValidModelContextWindows(
  inputs: Readonly<Record<string, string>>,
): Record<string, number> {
  const out: Record<string, number> = {};
  for (const [modelId, raw] of Object.entries(inputs)) {
    const trimmedId = modelId.trim();
    if (!trimmedId) continue;
    const parsed = parseModelContextWindowInput(raw);
    if (parsed.ok && parsed.value !== null) out[trimmedId] = parsed.value;
  }
  return out;
}
