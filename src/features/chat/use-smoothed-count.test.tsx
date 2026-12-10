import { act, render, screen } from "@testing-library/react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

import { useSmoothedCount } from "./metrics/use-smoothed-count";

function CountProbe({
  target,
  enabled = true,
  durationMs,
}: {
  target: number | undefined;
  enabled?: boolean;
  durationMs?: number;
}) {
  const value = useSmoothedCount(target, enabled, durationMs);
  return <output data-testid="count">{value === undefined ? "none" : String(value)}</output>;
}

function shown(): string {
  return screen.getByTestId("count").textContent ?? "";
}

// 手动驱动的 requestAnimationFrame 队列：每次 flush 以给定时间戳执行当前排队的回调。
let frameQueue: Map<number, FrameRequestCallback>;
let nextFrameId: number;

function flushFrame(timestampMs: number) {
  const callbacks = [...frameQueue.values()];
  frameQueue.clear();
  act(() => {
    for (const callback of callbacks) callback(timestampMs);
  });
}

function mockReducedMotion(matches: boolean) {
  Object.defineProperty(window, "matchMedia", {
    configurable: true,
    writable: true,
    value: (query: string) => ({
      matches: matches && query.includes("prefers-reduced-motion"),
      media: query,
      onchange: null,
      addEventListener: () => undefined,
      removeEventListener: () => undefined,
      addListener: () => undefined,
      removeListener: () => undefined,
      dispatchEvent: () => false,
    }),
  });
}

describe("useSmoothedCount", () => {
  beforeEach(() => {
    frameQueue = new Map();
    nextFrameId = 1;
    vi.spyOn(globalThis, "requestAnimationFrame").mockImplementation((callback) => {
      const id = nextFrameId;
      nextFrameId += 1;
      frameQueue.set(id, callback);
      return id;
    });
    vi.spyOn(globalThis, "cancelAnimationFrame").mockImplementation((id) => {
      frameQueue.delete(id);
    });
  });

  afterEach(() => {
    Reflect.deleteProperty(window, "matchMedia");
  });

  it("首次出现的数值直接显示，不从 0 计数（流首不虚构 0，历史加载不闪动）", () => {
    const { rerender } = render(<CountProbe target={undefined} />);
    expect(shown()).toBe("none");
    rerender(<CountProbe target={1500} />);
    expect(shown()).toBe("1500");
    expect(frameQueue.size).toBe(0);
  });

  it("数值增长时按缓出曲线逐帧过渡到目标值，期间单调不减且为整数", () => {
    const { rerender } = render(<CountProbe target={100} durationMs={400} />);
    rerender(<CountProbe target={1100} durationMs={400} />);
    // 变化当帧仍显示旧值，由动画帧推进。
    expect(shown()).toBe("100");

    flushFrame(1000); // 首帧记录起点
    expect(shown()).toBe("100");
    flushFrame(1100);
    const quarter = Number(shown());
    expect(quarter).toBeGreaterThan(100);
    expect(quarter).toBeLessThan(1100);
    expect(Number.isInteger(quarter)).toBe(true);
    // 缓出：前 1/4 时长走过的距离超过 1/4。
    expect(quarter - 100).toBeGreaterThan(250);

    flushFrame(1300);
    const later = Number(shown());
    expect(later).toBeGreaterThanOrEqual(quarter);
    expect(later).toBeLessThan(1100);

    flushFrame(1400);
    expect(shown()).toBe("1100");
    // 到达目标后不再排帧。
    expect(frameQueue.size).toBe(0);
  });

  it("过渡途中目标再次增长时从当前显示值续接，不回跳", () => {
    const { rerender } = render(<CountProbe target={0} durationMs={400} />);
    rerender(<CountProbe target={1000} durationMs={400} />);
    flushFrame(0);
    flushFrame(200);
    const mid = Number(shown());
    expect(mid).toBeGreaterThan(0);

    rerender(<CountProbe target={2000} durationMs={400} />);
    expect(Number(shown())).toBe(mid);
    flushFrame(210);
    flushFrame(220);
    expect(Number(shown())).toBeGreaterThanOrEqual(mid);
    flushFrame(610);
    expect(shown()).toBe("2000");
  });

  it("数值下降（如流中累计被权威用量校正）或变为缺失时立即跳到新值", () => {
    const { rerender } = render(<CountProbe target={5000} />);
    rerender(<CountProbe target={4200} />);
    expect(shown()).toBe("4200");
    expect(frameQueue.size).toBe(0);

    rerender(<CountProbe target={undefined} />);
    expect(shown()).toBe("none");
  });

  it("enabled=false（回合已收口）时新值立即精确落定，并取消进行中的过渡", () => {
    const { rerender } = render(<CountProbe target={100} />);
    rerender(<CountProbe target={900} />);
    expect(frameQueue.size).toBe(1);
    rerender(<CountProbe target={1300} enabled={false} />);
    expect(shown()).toBe("1300");
    expect(frameQueue.size).toBe(0);
  });

  it("enabled 转为 false 而目标值不变时，进行中的过渡同样立即落定", () => {
    const { rerender } = render(<CountProbe target={100} />);
    rerender(<CountProbe target={900} />);
    expect(frameQueue.size).toBe(1);
    flushFrame(0);
    flushFrame(100);
    expect(Number(shown())).toBeLessThan(900);
    rerender(<CountProbe target={900} enabled={false} />);
    expect(shown()).toBe("900");
    expect(frameQueue.size).toBe(0);
  });

  it("系统开启减少动态效果时直接显示新值，不排动画帧", () => {
    mockReducedMotion(true);
    const { rerender } = render(<CountProbe target={100} />);
    rerender(<CountProbe target={9000} />);
    expect(shown()).toBe("9000");
    expect(frameQueue.size).toBe(0);
  });

  it("卸载时取消未完成的动画帧", () => {
    const { rerender, unmount } = render(<CountProbe target={100} />);
    rerender(<CountProbe target={900} />);
    expect(frameQueue.size).toBe(1);
    unmount();
    expect(frameQueue.size).toBe(0);
  });
});
