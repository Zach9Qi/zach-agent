// @vitest-environment node
import { describe, expect, it } from "vitest";

import {
  formatContextWindowCompact,
  formatExactMicroUsdCost,
  formatExactTokenCount,
  formatMetadataSourceDescription,
  formatMetadataSourceLabel,
  formatMicroUsdCost,
  formatModelMetaTooltip,
  formatModelPricingCompact,
  formatUsdPerMillion,
  getDistinctModelDisplayName,
} from "./model-metadata";

describe("model-metadata 纯函数格式化与来源语义", () => {
  it("formatContextWindowCompact 与 formatExactTokenCount 准确缩放并千分位格式化", () => {
    expect(formatExactTokenCount(200_000)).toBe("200,000");
    expect(formatExactTokenCount(-5)).toBe("0");
    expect(formatContextWindowCompact(1_024)).toBe("1k");
    expect(formatContextWindowCompact(32_768)).toBe("32.8k");
    expect(formatContextWindowCompact(128_000)).toBe("128k");
    expect(formatContextWindowCompact(131_072)).toBe("131k");
    expect(formatContextWindowCompact(200_000)).toBe("200k");
    expect(formatContextWindowCompact(1_000_000)).toBe("1M");
    expect(formatContextWindowCompact(1_500_000)).toBe("1.5M");
    expect(formatContextWindowCompact(10_000_000)).toBe("10M");
  });

  it("formatUsdPerMillion 与 formatModelPricingCompact 按 USD 口径处理整数、小单价、免费与缺省", () => {
    expect(formatUsdPerMillion(0)).toBe("$0");
    expect(formatUsdPerMillion(-0)).toBe("$0");
    expect(formatUsdPerMillion(3)).toBe("$3");
    expect(formatUsdPerMillion(1.5)).toBe("$1.5");
    expect(formatUsdPerMillion(1.2584)).toBe("$1.26");
    expect(formatUsdPerMillion(0.6)).toBe("$0.6");
    expect(formatUsdPerMillion(0.15)).toBe("$0.15");
    expect(formatUsdPerMillion(0.018)).toBe("$0.018");
    expect(formatUsdPerMillion(0.007)).toBe("$0.007");
    expect(formatUsdPerMillion(0.0075)).toBe("$0.0075");
    expect(formatUsdPerMillion(0.00025)).toBe("$0.00025");
    expect(formatUsdPerMillion(-1)).toBe("");
    expect(formatUsdPerMillion(Number.NaN)).toBe("");

    expect(formatModelPricingCompact(undefined)).toBeNull();
    expect(formatModelPricingCompact(null)).toBeNull();
    expect(formatModelPricingCompact({ inputPerMillion: 0, outputPerMillion: 0 })).toBe("$0");
    expect(formatModelPricingCompact({ inputPerMillion: 0.13, outputPerMillion: 0 })).toBe(
      "$0.13 / $0",
    );
    expect(formatModelPricingCompact({ inputPerMillion: 3, outputPerMillion: 15 })).toBe(
      "$3 / $15",
    );
    expect(formatModelPricingCompact({ inputPerMillion: 0.007, outputPerMillion: 0.025 })).toBe(
      "$0.007 / $0.025",
    );
    expect(
      formatModelPricingCompact({ inputPerMillion: Number.POSITIVE_INFINITY, outputPerMillion: 1 }),
    ).toBeNull();
  });

  it("来源语义标签、distinct displayName 与完整 tooltip 组装正确", () => {
    expect(formatMetadataSourceLabel("override")).toBe("覆写");
    expect(formatMetadataSourceLabel("catalog")).toBe("目录");
    expect(formatMetadataSourceLabel("catalog_inferred")).toBe("推断");
    expect(formatMetadataSourceLabel("default")).toBe("默认");
    expect(formatMetadataSourceDescription("catalog_inferred")).toBe("目录推断");

    expect(getDistinctModelDisplayName("gpt-5", "gpt-5")).toBeNull();
    expect(getDistinctModelDisplayName("gpt-5", "  ")).toBeNull();
    expect(getDistinctModelDisplayName("gpt-5", " GPT-5 ")).toBe("GPT-5");

    const tooltip = formatModelMetaTooltip("claude-sonnet-4-5", {
      displayName: "Claude Sonnet 4.5",
      contextWindow: 200_000,
      contextWindowSource: "catalog",
      maxOutputTokens: 64_000,
      pricing: {
        inputPerMillion: 3,
        outputPerMillion: 15,
        cacheReadPerMillion: 0.3,
        cacheWritePerMillion: 3.75,
        contextTiers: [{ aboveInputTokens: 200_000, inputPerMillion: 6, outputPerMillion: 22.5 }],
      },
      pricingSource: "catalog_inferred",
    });
    expect(tooltip).toBe(
      "Claude Sonnet 4.5 (claude-sonnet-4-5) · 上下文：200,000 tokens（目录参考） · 最大输出：64,000 tokens · 定价（/1M）：输入 $3 / 输出 $15 / 缓存读 $0.3 / 缓存写 $3.75（目录推断，含长上下文阶梯）",
    );
  });

  it("formatMicroUsdCost 与 formatExactMicroUsdCost 区分免费 $0、亚毫级 < $0.001 与缺省 null", () => {
    expect(formatMicroUsdCost(undefined)).toBeNull();
    expect(formatMicroUsdCost(null)).toBeNull();
    expect(formatMicroUsdCost(-1)).toBeNull();
    expect(formatMicroUsdCost(Number.NaN)).toBeNull();
    expect(formatMicroUsdCost(0)).toBe("$0");
    expect(formatMicroUsdCost(1)).toBe("< $0.001");
    expect(formatMicroUsdCost(700)).toBe("< $0.001");
    expect(formatMicroUsdCost(999)).toBe("< $0.001");
    expect(formatMicroUsdCost(1_000)).toBe("$0.001");
    expect(formatMicroUsdCost(12_000)).toBe("$0.012");
    expect(formatMicroUsdCost(100_000)).toBe("$0.1");
    expect(formatMicroUsdCost(999_600)).toBe("$1");
    expect(formatMicroUsdCost(1_250_000)).toBe("$1.25");

    expect(formatExactMicroUsdCost(undefined)).toBeNull();
    expect(formatExactMicroUsdCost(0)).toBe("$0");
    expect(formatExactMicroUsdCost(1)).toBe("$0.000001");
    expect(formatExactMicroUsdCost(700)).toBe("$0.0007");
    expect(formatExactMicroUsdCost(12_000)).toBe("$0.012");
    expect(formatExactMicroUsdCost(1_250_000)).toBe("$1.25");
  });
});
