import { describe, expect, it } from "vitest";

import {
  formatMessageIsoDateTime,
  formatMessageTimestamp,
  getRewindDisabledReason,
  isCommittedUserMessage,
  isTerminalAssistantStatus,
} from "./message-time";

describe("message-time 工具", () => {
  it("按本地时区 24 小时制格式化 yyyy-MM-dd HH:mm:ss，非法或缺失返回 null", () => {
    const midnight = new Date(2026, 0, 5, 0, 5, 9).getTime();
    const afternoon = new Date(2026, 11, 9, 14, 7, 3).getTime();
    const lateNight = new Date(2026, 11, 31, 23, 59, 59).getTime();

    expect(formatMessageTimestamp(midnight)).toBe("2026-01-05 00:05:09");
    expect(formatMessageTimestamp(afternoon)).toBe("2026-12-09 14:07:03");
    expect(formatMessageTimestamp(lateNight)).toBe("2026-12-31 23:59:59");
    expect(formatMessageIsoDateTime(afternoon)).toBe(new Date(afternoon).toISOString());

    expect(formatMessageTimestamp(undefined)).toBeNull();
    expect(formatMessageTimestamp(Number.NaN)).toBeNull();
    expect(formatMessageTimestamp(Number.POSITIVE_INFINITY)).toBeNull();
    expect(formatMessageIsoDateTime(undefined)).toBeUndefined();
  });

  it("仅在助手进入终态时返回 true，流式与缺省态返回 false", () => {
    expect(isTerminalAssistantStatus("completed")).toBe(true);
    expect(isTerminalAssistantStatus("cancelled")).toBe(true);
    expect(isTerminalAssistantStatus("max_steps_exceeded")).toBe(true);
    expect(isTerminalAssistantStatus("failed")).toBe(true);
    expect(isTerminalAssistantStatus("streaming")).toBe(false);
    expect(isTerminalAssistantStatus(undefined)).toBe(false);
  });

  it("准确判定已落盘用户消息与回退禁用条件", () => {
    const committed = { id: "s-1:msg:0", role: "user" as const, createdAtMs: 1_700_000_000_000 };
    const optimistic = { id: "msg-1", role: "user" as const, createdAtMs: 1_700_000_000_000 };
    const missingTs = { id: "s-1:msg:0", role: "user" as const };

    expect(isCommittedUserMessage(committed)).toBe(true);
    expect(isCommittedUserMessage(optimistic)).toBe(false);
    expect(isCommittedUserMessage(missingTs)).toBe(false);
    expect(
      isCommittedUserMessage({ id: "s-1:msg:1", role: "assistant", createdAtMs: 1_700_000_000_000 }),
    ).toBe(false);

    expect(
      getRewindDisabledReason(committed, { isDesktop: true, isStreaming: false }),
    ).toBeNull();
    expect(
      getRewindDisabledReason(committed, { isDesktop: false, isStreaming: false }),
    ).toBe("桌面应用中可回退");
    expect(
      getRewindDisabledReason(committed, { isDesktop: true, isStreaming: true }),
    ).toBe("生成中无法回退");
    expect(
      getRewindDisabledReason(committed, {
        isDesktop: true,
        isStreaming: false,
        sessionLoading: true,
      }),
    ).toBe("会话加载中");
    expect(
      getRewindDisabledReason(committed, {
        isDesktop: true,
        isStreaming: false,
        rewindBusy: true,
      }),
    ).toBe("正在准备回退");
    expect(
      getRewindDisabledReason(optimistic, { isDesktop: true, isStreaming: false }),
    ).toBe("消息尚未落盘");
    expect(
      getRewindDisabledReason(missingTs, { isDesktop: true, isStreaming: false }),
    ).toBe("消息尚未落盘");
  });
});
