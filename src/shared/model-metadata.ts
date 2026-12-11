import type { MetadataSource, ModelPricingDto, ResolvedModelMetaDto } from "@/types/ipc-provider";

const SOURCE_SHORT_LABELS: Readonly<Record<MetadataSource, string>> = {
  override: "覆写",
  catalog: "目录",
  catalog_inferred: "推断",
  default: "默认",
};

const SOURCE_DESCRIPTION_LABELS: Readonly<Record<MetadataSource, string>> = {
  override: "自定义覆写",
  catalog: "目录参考",
  catalog_inferred: "目录推断",
  default: "默认兜底",
};

/** 格式化精确 Token 计数为千分位整数串（用于 tooltip 与精确标注）。 */
export function formatExactTokenCount(tokens: number): string {
  return String(Math.max(0, Math.round(tokens))).replace(/\B(?=(\d{3})+(?!\d))/g, ",");
}

/** 将上下文窗口 Token 数格式化为紧凑缩写（如 `32.8k`、`200k`、`1M`）。 */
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

/** 将百万 Token 美元单价格式化为紧凑金额串（免费 `$0`，小单价保留有效小数且无科学计数法）。 */
export function formatUsdPerMillion(usd: number): string {
  if (!Number.isFinite(usd) || usd < 0) return "";
  if (usd === 0) return "$0";
  let decimals: number;
  if (usd >= 1) {
    decimals = 2;
  } else if (usd >= 0.01) {
    decimals = 3;
  } else if (usd >= 0.001) {
    decimals = 4;
  } else {
    const sig = Number(usd.toPrecision(2));
    const mag = Math.floor(Math.log10(sig));
    decimals = Math.min(12, Math.max(4, 1 - mag));
    return `$${sig.toFixed(decimals).replace(/\.?0+$/, "")}`;
  }
  const rounded = Number(usd.toFixed(decimals));
  return `$${rounded.toFixed(decimals).replace(/\.?0+$/, "")}`;
}

/** 紧凑展示百万 Token 输入/输出美元单价；全免费返回 `"$0"`，无定价返回 `null`。 */
export function formatModelPricingCompact(
  pricing: Pick<ModelPricingDto, "inputPerMillion" | "outputPerMillion"> | null | undefined,
): string | null {
  if (!pricing) return null;
  if (
    !Number.isFinite(pricing.inputPerMillion) ||
    !Number.isFinite(pricing.outputPerMillion) ||
    pricing.inputPerMillion < 0 ||
    pricing.outputPerMillion < 0
  ) {
    return null;
  }
  if (pricing.inputPerMillion === 0 && pricing.outputPerMillion === 0) {
    return "$0";
  }
  return `${formatUsdPerMillion(pricing.inputPerMillion)} / ${formatUsdPerMillion(pricing.outputPerMillion)}`;
}

function validateMicroUsdInput(microUsd: number | null | undefined): number | null {
  if (microUsd === undefined || microUsd === null || !Number.isFinite(microUsd) || microUsd < 0) {
    return null;
  }
  return Math.round(microUsd);
}

/** 紧凑格式化锁存的微美元费用：`$0` 免费、`1..999` 显示 `< $0.001`、其余 `$0.012`/`$1.25`；缺失返回 `null`。 */
export function formatMicroUsdCost(microUsd: number | null | undefined): string | null {
  const normalized = validateMicroUsdInput(microUsd);
  if (normalized === null) return null;
  if (normalized === 0) return "$0";
  if (normalized < 1_000) return "< $0.001";
  const usd = normalized / 1_000_000;
  const decimals = usd >= 1 ? 2 : 3;
  return `$${usd.toFixed(decimals).replace(/\.?0+$/, "")}`;
}

/** 精确格式化锁存的微美元费用（最多 6 位小数去尾零，无科学计数法）；缺失返回 `null`。 */
export function formatExactMicroUsdCost(microUsd: number | null | undefined): string | null {
  const normalized = validateMicroUsdInput(microUsd);
  if (normalized === null) return null;
  if (normalized === 0) return "$0";
  const usd = normalized / 1_000_000;
  return `$${usd.toFixed(6).replace(/\.?0+$/, "")}`;
}

/** 返回元数据来源的短标签（`覆写` / `目录` / `推断` / `默认`）。 */
export function formatMetadataSourceLabel(source: MetadataSource): string {
  return SOURCE_SHORT_LABELS[source];
}

/** 返回元数据来源的语义说明（供悬浮提示与无障碍文本使用）。 */
export function formatMetadataSourceDescription(source: MetadataSource): string {
  return SOURCE_DESCRIPTION_LABELS[source];
}

/** 仅在展示名非空且与模型 ID 不同时返回规范化展示名，否则返回 `null`。 */
export function getDistinctModelDisplayName(
  modelId: string,
  displayName: string | undefined,
): string | null {
  const trimmed = displayName?.trim();
  if (!trimmed || trimmed === modelId.trim()) {
    return null;
  }
  return trimmed;
}

/** 组装单模型解析元数据的完整悬浮提示文本（含展示名、精确上下文上限、输出上限与全项单价）。 */
export function formatModelMetaTooltip(
  modelId: string,
  meta: Partial<ResolvedModelMetaDto>,
): string {
  const parts: string[] = [];
  const distinctName = getDistinctModelDisplayName(modelId, meta.displayName);
  if (distinctName) {
    parts.push(`${distinctName} (${modelId})`);
  }
  if (meta.contextWindow !== undefined) {
    const src = meta.contextWindowSource
      ? `（${formatMetadataSourceDescription(meta.contextWindowSource)}）`
      : "";
    parts.push(`上下文：${formatExactTokenCount(meta.contextWindow)} tokens${src}`);
  }
  if (meta.maxOutputTokens !== undefined) {
    parts.push(`最大输出：${formatExactTokenCount(meta.maxOutputTokens)} tokens`);
  }
  if (meta.pricing) {
    const p = meta.pricing;
    const priceParts = [
      `输入 ${formatUsdPerMillion(p.inputPerMillion)}`,
      `输出 ${formatUsdPerMillion(p.outputPerMillion)}`,
    ];
    if (p.cacheReadPerMillion !== undefined) {
      priceParts.push(`缓存读 ${formatUsdPerMillion(p.cacheReadPerMillion)}`);
    }
    if (p.cacheWritePerMillion !== undefined) {
      priceParts.push(`缓存写 ${formatUsdPerMillion(p.cacheWritePerMillion)}`);
    }
    const priceSuffixes: string[] = [];
    if (meta.pricingSource) {
      priceSuffixes.push(formatMetadataSourceDescription(meta.pricingSource));
    }
    if (p.contextTiers && p.contextTiers.length > 0) {
      priceSuffixes.push("含长上下文阶梯");
    }
    const suffixText = priceSuffixes.length > 0 ? `（${priceSuffixes.join("，")}）` : "";
    parts.push(`定价（/1M）：${priceParts.join(" / ")}${suffixText}`);
  }
  return parts.join(" · ");
}
