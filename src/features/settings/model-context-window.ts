import { parseBoundedIntInput } from "@/lib/format";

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
  windows: Readonly<Record<string, number>>,
): Record<string, string> {
  const out: Record<string, string> = {};
  for (const [modelId, tokens] of Object.entries(windows)) {
    const trimmed = modelId.trim();
    if (trimmed) out[trimmed] = String(tokens);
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
