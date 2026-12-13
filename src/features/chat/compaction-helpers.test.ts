// @vitest-environment node
import { describe, expect, it } from "vitest";

import type { ContextStatusDto, SessionCompactionDto } from "@/types/ipc-chat";
import type { ChatMessage } from "@/types/ui-chat";

import {
  buildContextBreakdownItems,
  computeContextUsageBar,
  computeContextUsagePercent,
  formatContextUsagePercent,
  interleaveMessagesAndCompactions,
  isDisplayableExactContextStatus,
  MAX_COMPACT_FOCUS_CHARS,
  resolveContextPressureLevel,
  upsertCompactionRecord,
  validateCompactFocus,
} from "./compaction/compaction-helpers";

function makeContextStatus(override?: Partial<ContextStatusDto>): ContextStatusDto {
  return {
    usedTokens: 42_000,
    breakdown: {
      systemTokens: 2_000,
      toolsTokens: 8_000,
      summaryTokens: 0,
      conversationTokens: 22_000,
      toolIoTokens: 10_000,
      mediaTokens: 0,
    },
    windowTokens: 100_000,
    windowTokensKnown: true,
    inputBudgetTokens: 90_000,
    autoCompactThresholdTokens: 76_500,
    usageSource: "exact",
    compactionRecommended: false,
    appliedMicroPrune: false,
    appliedHardTruncate: false,
    ...override,
  };
}

function makeCompaction(override?: Partial<SessionCompactionDto>): SessionCompactionDto {
  return {
    id: "cmp-1",
    sessionId: "sess-1",
    anchorTurnSeq: 2,
    sourceMaxSeq: 3,
    firstKeptSeq: 4,
    summaryText: "### 当前目标\n完成压缩 UI",
    triggerKind: "manual",
    tokensBefore: 48_000,
    tokensAfter: 11_000,
    readFiles: [],
    modifiedFiles: [],
    createdAtMs: 3_000,
    ...override,
  };
}

describe("validateCompactFocus", () => {
  it("按后端边界校验保留重点的控制字符与字符数上限", () => {
    expect(validateCompactFocus(undefined)).toEqual({ ok: true });
    expect(validateCompactFocus("   ")).toEqual({ ok: true });
    expect(validateCompactFocus("保留核心接口")).toEqual({ ok: true, value: "保留核心接口" });

    const withNul = validateCompactFocus("abc\u0000def");
    expect(withNul.ok).toBe(false);

    const exactLimit = "a".repeat(MAX_COMPACT_FOCUS_CHARS);
    expect(validateCompactFocus(exactLimit)).toEqual({ ok: true, value: exactLimit });

    const overLimit = validateCompactFocus("a".repeat(MAX_COMPACT_FOCUS_CHARS + 1));
    expect(overLimit.ok).toBe(false);
  });
});

describe("上下文显隐判定、水位压力分级与单段进度条计算", () => {
  it("仅在 usageSource 为 exact 且 usedTokens > 0 时允许展示上下文微项", () => {
    expect(isDisplayableExactContextStatus(null)).toBe(false);
    expect(isDisplayableExactContextStatus(undefined)).toBe(false);
    expect(
      isDisplayableExactContextStatus(makeContextStatus({ usageSource: "estimated" })),
    ).toBe(false);
    expect(
      isDisplayableExactContextStatus(makeContextStatus({ usageSource: "exact_plus_delta" })),
    ).toBe(false);
    expect(
      isDisplayableExactContextStatus(makeContextStatus({ usageSource: "exact", usedTokens: 0 })),
    ).toBe(false);
    expect(isDisplayableExactContextStatus(makeContextStatus())).toBe(true);
    expect(
      isDisplayableExactContextStatus(
        makeContextStatus({ usageSource: "exact", windowTokensKnown: false }),
      ),
    ).toBe(true);
  });

  it("准确格式化 0%、<1%、常规百分比与超窗百分比", () => {
    expect(formatContextUsagePercent(makeContextStatus({ usedTokens: 0 }))).toBe("0%");
    expect(formatContextUsagePercent(makeContextStatus({ usedTokens: 200, windowTokens: 100_000 }))).toBe("<1%");
    expect(formatContextUsagePercent(makeContextStatus({ usedTokens: 42_000 }))).toBe("42%");
    expect(computeContextUsagePercent(makeContextStatus({ usedTokens: 105_000 }))).toBe(105);
  });

  it("按阈值、建议标记、95%、硬裁剪与未知窗口正确推导压力级别", () => {
    expect(resolveContextPressureLevel(makeContextStatus())).toBe("normal");
    expect(
      resolveContextPressureLevel(makeContextStatus({ compactionRecommended: true })),
    ).toBe("warning");
    expect(
      resolveContextPressureLevel(makeContextStatus({ usedTokens: 76_500 })),
    ).toBe("warning");
    expect(
      resolveContextPressureLevel(makeContextStatus({ usedTokens: 95_000 })),
    ).toBe("critical");
    expect(
      resolveContextPressureLevel(makeContextStatus({ usedTokens: 50_000, appliedHardTruncate: true })),
    ).toBe("critical");
    expect(
      resolveContextPressureLevel(
        makeContextStatus({
          usedTokens: 195_000,
          windowTokens: 200_000,
          windowTokensKnown: false,
          compactionRecommended: true,
        }),
      ),
    ).toBe("normal");
  });

  it("计算单段总占用进度条并在超窗时钳位至 100%，窗口未对齐时归零", () => {
    expect(computeContextUsageBar(makeContextStatus())).toEqual({
      usedPercent: 42,
      thresholdPercent: 77,
    });

    expect(
      computeContextUsageBar(
        makeContextStatus({
          usedTokens: 120_000,
          windowTokens: 100_000,
        }),
      ),
    ).toEqual({
      usedPercent: 100,
      thresholdPercent: 77,
    });

    expect(
      computeContextUsageBar(makeContextStatus({ autoCompactThresholdTokens: 0 })),
    ).toEqual({
      usedPercent: 42,
      thresholdPercent: null,
    });

    expect(
      computeContextUsageBar(makeContextStatus({ windowTokensKnown: false })),
    ).toEqual({
      usedPercent: 0,
      thresholdPercent: null,
    });
  });

  it("buildContextBreakdownItems 按固定六模块顺序过滤 0 值并计算估算占比", () => {
    expect(buildContextBreakdownItems(makeContextStatus())).toEqual([
      { key: "system", label: "系统指令", tokens: 2_000, sharePercent: 4.76, shareLabel: "5%" },
      { key: "tools", label: "工具定义", tokens: 8_000, sharePercent: 19.05, shareLabel: "19%" },
      { key: "conversation", label: "对话文本", tokens: 22_000, sharePercent: 52.38, shareLabel: "52%" },
      { key: "toolIo", label: "工具调用与输出", tokens: 10_000, sharePercent: 23.81, shareLabel: "24%" },
    ]);

    // 全部 6 个模块均非零且窗口未对齐时，仍按已用总和计算构成占比，不依赖兜底窗口
    const allSix = buildContextBreakdownItems(
      makeContextStatus({
        usedTokens: 100_000,
        windowTokensKnown: false,
        breakdown: {
          systemTokens: 10_000,
          toolsTokens: 15_000,
          summaryTokens: 5_000,
          conversationTokens: 40_000,
          toolIoTokens: 20_000,
          mediaTokens: 10_000,
        },
      }),
    );
    expect(allSix.map((item) => [item.key, item.label, item.shareLabel])).toEqual([
      ["system", "系统指令", "10%"],
      ["tools", "工具定义", "15%"],
      ["summary", "压缩摘要", "5%"],
      ["conversation", "对话文本", "40%"],
      ["toolIo", "工具调用与输出", "20%"],
      ["media", "图片附件", "10%"],
    ]);

    // 单模块非零为 100%；多模块极端悬殊时小项 <1%、大项封顶 99%；全零返回空数组
    expect(
      buildContextBreakdownItems(
        makeContextStatus({
          usedTokens: 5_000,
          breakdown: {
            systemTokens: 0,
            toolsTokens: 0,
            summaryTokens: 0,
            conversationTokens: 5_000,
            toolIoTokens: 0,
            mediaTokens: 0,
          },
        }),
      ),
    ).toEqual([
      { key: "conversation", label: "对话文本", tokens: 5_000, sharePercent: 100, shareLabel: "100%" },
    ]);

    expect(
      buildContextBreakdownItems(
        makeContextStatus({
          usedTokens: 100_000,
          breakdown: {
            systemTokens: 100,
            toolsTokens: 0,
            summaryTokens: 0,
            conversationTokens: 99_900,
            toolIoTokens: 0,
            mediaTokens: 0,
          },
        }),
      ),
    ).toEqual([
      { key: "system", label: "系统指令", tokens: 100, sharePercent: 0.1, shareLabel: "<1%" },
      { key: "conversation", label: "对话文本", tokens: 99_900, sharePercent: 99.9, shareLabel: "99%" },
    ]);

    expect(
      buildContextBreakdownItems(
        makeContextStatus({
          breakdown: {
            systemTokens: 0,
            toolsTokens: 0,
            summaryTokens: 0,
            conversationTokens: 0,
            toolIoTokens: 0,
            mediaTokens: 0,
          },
        }),
      ),
    ).toEqual([]);
  });
});

describe("interleaveMessagesAndCompactions 与 upsertCompactionRecord", () => {
  it("手动压缩落在对话末尾，后续新轮次自动排在其后", () => {
    const messages: ChatMessage[] = [
      { id: "u1", role: "user", content: "第一问", createdAtMs: 1_000 },
      { id: "a1", role: "assistant", content: "第一答", createdAtMs: 1_500, status: "completed" },
      { id: "u2", role: "user", content: "第二问", createdAtMs: 4_000 },
    ];
    const items = interleaveMessagesAndCompactions(messages, [
      makeCompaction({ id: "cmp-manual", createdAtMs: 3_000 }),
    ]);
    expect(items.map((i) => (i.kind === "message" ? i.message.id : i.compaction.id))).toEqual([
      "u1",
      "a1",
      "cmp-manual",
      "u2",
    ]);
  });

  it("流中自动压缩与历史重载后均严格位于触发轮用户消息与助手回复之间", () => {
    const cmp = makeCompaction({ id: "cmp-auto", triggerKind: "auto", createdAtMs: 4_200 });
    const liveMessages: ChatMessage[] = [
      { id: "u1", role: "user", content: "旧问", createdAtMs: 1_000 },
      { id: "a1", role: "assistant", content: "旧答", createdAtMs: 1_500, status: "completed" },
      { id: "u2", role: "user", content: "触发轮", createdAtMs: 4_000 },
      { id: "a2", role: "assistant", content: "", status: "streaming" },
    ];
    const reloadedMessages: ChatMessage[] = [
      ...liveMessages.slice(0, 3),
      { id: "a2", role: "assistant", content: "新答", createdAtMs: 5_000, status: "completed" },
    ];

    const liveOrder = interleaveMessagesAndCompactions(liveMessages, [cmp]).map((i) =>
      i.kind === "message" ? i.message.id : i.compaction.id,
    );
    const reloadedOrder = interleaveMessagesAndCompactions(reloadedMessages, [cmp]).map((i) =>
      i.kind === "message" ? i.message.id : i.compaction.id,
    );

    expect(liveOrder).toEqual(["u1", "a1", "u2", "cmp-auto", "a2"]);
    expect(reloadedOrder).toEqual(liveOrder);
  });

  it("按 id 去重并维持时间升序", () => {
    const c1 = makeCompaction({ id: "cmp-1", createdAtMs: 5_000 });
    const c2 = makeCompaction({ id: "cmp-2", createdAtMs: 2_000 });
    const c1Updated = makeCompaction({ id: "cmp-1", createdAtMs: 5_000, summaryText: "更新后" });

    const merged = upsertCompactionRecord(upsertCompactionRecord([c1], c2), c1Updated);
    expect(merged.map((c) => c.id)).toEqual(["cmp-2", "cmp-1"]);
    expect(merged[1]?.summaryText).toBe("更新后");
  });
});
