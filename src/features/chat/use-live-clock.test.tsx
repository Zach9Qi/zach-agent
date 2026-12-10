import { act, render, screen } from "@testing-library/react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

import { useLiveClock } from "./metrics/use-live-clock";
import { computeLiveElapsedMs } from "./timeline/step-format";

function ClockProbe({ active, intervalMs }: { active: boolean; intervalMs?: number }) {
  const nowMs = useLiveClock(active, intervalMs);
  return <output data-testid="clock-now">{nowMs}</output>;
}

describe("useLiveClock", () => {
  beforeEach(() => {
    vi.useFakeTimers();
    vi.setSystemTime(10_000);
  });

  afterEach(() => {
    vi.useRealTimers();
  });

  it("仅在 active=true 时按 intervalMs 刷新时间戳，空闲与卸载时零后台定时器", () => {
    const { rerender, unmount } = render(<ClockProbe active={false} />);
    expect(screen.getByTestId("clock-now")).toHaveTextContent("10000");
    expect(vi.getTimerCount()).toBe(0);

    // 切为 active=true 后启动 100ms 定时器并随时间前进。
    rerender(<ClockProbe active={true} />);
    expect(vi.getTimerCount()).toBe(1);

    act(() => {
      vi.advanceTimersByTime(350);
    });
    expect(screen.getByTestId("clock-now")).toHaveTextContent("10300");

    // 暂停时立刻清理定时器，时间流逝不刷新。
    rerender(<ClockProbe active={false} />);
    expect(vi.getTimerCount()).toBe(0);
    act(() => {
      vi.advanceTimersByTime(2000);
    });
    expect(screen.getByTestId("clock-now")).toHaveTextContent("10300");

    // 卸载时清理定时器无泄漏。
    rerender(<ClockProbe active={true} />);
    expect(vi.getTimerCount()).toBe(1);
    unmount();
    expect(vi.getTimerCount()).toBe(0);
  });

  it("审批暂停 5 秒后切回 active=true 时绘制前立即同步最新时间，恢复首帧绝不闪现 0.0s 且单调不回退", () => {
    const { rerender } = render(<ClockProbe active={true} />);
    expect(screen.getByTestId("clock-now")).toHaveTextContent("10000");

    // 运行 400ms 后进入审批暂停。
    act(() => {
      vi.advanceTimersByTime(400);
    });
    expect(screen.getByTestId("clock-now")).toHaveTextContent("10400");

    rerender(<ClockProbe active={false} />);
    expect(vi.getTimerCount()).toBe(0);

    // 审批挂起 5000ms，期间时钟保持 10400。
    act(() => {
      vi.advanceTimersByTime(5000);
    });
    expect(screen.getByTestId("clock-now")).toHaveTextContent("10400");

    // 审批恢复（active=false -> true）：不推进定时器，首帧即同步为 15400，扣除 5000ms 等待后稳定为 400ms（非 0.0s）。
    rerender(<ClockProbe active={true} />);
    const syncedNow = Number(screen.getByTestId("clock-now").textContent);
    expect(syncedNow).toBe(15400);
    expect(
      computeLiveElapsedMs({ startedAtMs: 10000, excludedWaitMs: 5000 }, syncedNow),
    ).toBe(400);

    // 即使系统时钟偶发回调，useLiveClock 返回值依然保持单调不回退。
    vi.setSystemTime(12000);
    act(() => {
      vi.advanceTimersByTime(100);
    });
    expect(Number(screen.getByTestId("clock-now").textContent)).toBe(15400);
  });
});
