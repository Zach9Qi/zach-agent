import { act, fireEvent, render, screen } from "@testing-library/react";
import { useCallback, useEffect } from "react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

import { useStickToBottom, WHEEL_SETTLE_MS } from "./use-stick-to-bottom";

// jsdom 不做布局：scrollHeight/clientHeight 恒为 0，ResizeObserver 不存在。
// 这里给滚动容器装上可控的几何量，并用手动触发的 ResizeObserver 模拟“内容长高”。
interface Geometry {
  scrollHeight: number;
  clientHeight: number;
}

const observers: { callback: ResizeObserverCallback; targets: Element[] }[] = [];

class MockResizeObserver {
  private readonly entry: { callback: ResizeObserverCallback; targets: Element[] };
  constructor(callback: ResizeObserverCallback) {
    this.entry = { callback, targets: [] };
    observers.push(this.entry);
  }
  observe(target: Element) {
    this.entry.targets.push(target);
  }
  unobserve() {}
  disconnect() {
    const index = observers.indexOf(this.entry);
    if (index >= 0) observers.splice(index, 1);
  }
}

function fireContentResize() {
  for (const { callback, targets } of [...observers]) {
    if (targets.length > 0) callback([], {} as ResizeObserver);
  }
}

function fireResizeFor(target: Element) {
  for (const { callback, targets } of [...observers]) {
    if (targets.includes(target)) callback([], {} as ResizeObserver);
  }
}

function attachGeometry(el: HTMLElement, geometry: Geometry, clamp = true) {
  Object.defineProperty(el, "scrollHeight", { configurable: true, get: () => geometry.scrollHeight });
  Object.defineProperty(el, "clientHeight", { configurable: true, get: () => geometry.clientHeight });
  if (clamp) clampScrollTop(el, geometry);
}

const geometry: Geometry = { scrollHeight: 1000, clientHeight: 400 };

function Harness({
  resetKey,
  mounted = true,
  clamp = true,
  onRender,
}: {
  resetKey: string;
  mounted?: boolean;
  clamp?: boolean;
  onRender?: (snapshot: { isAtBottom: boolean; scrollRef: unknown; contentRef: unknown; pinToBottom: unknown }) => void;
}) {
  const { scrollRef, contentRef, pinToBottom, isAtBottom } = useStickToBottom(resetKey);
  useEffect(() => {
    onRender?.({ isAtBottom, scrollRef, contentRef, pinToBottom });
  });
  const attachScroller = useCallback(
    (el: HTMLDivElement | null) => {
      if (el) attachGeometry(el, geometry, clamp);
      return scrollRef(el);
    },
    [clamp, scrollRef],
  );
  return (
    <>
      <button type="button" onClick={pinToBottom}>
        回到底部
      </button>
      <span data-testid="at-bottom">{String(isAtBottom)}</span>
      {mounted && (
        <div data-testid="scroller" ref={attachScroller}>
          <div ref={contentRef}>
            <pre data-testid="inner" className="overflow-y-auto">
              <span data-testid="inner-text">实时工具输出</span>
            </pre>
          </div>
        </div>
      )}
    </>
  );
}

function isAtBottomFlag(container: HTMLElement): boolean {
  const el = container.querySelector<HTMLElement>('[data-testid="at-bottom"]');
  if (!el) throw new Error("缺少贴底状态标记");
  return el.textContent === "true";
}

function scroller(container: HTMLElement): HTMLElement {
  const el = container.querySelector<HTMLElement>('[data-testid="scroller"]');
  if (!el) throw new Error("缺少滚动容器");
  return el;
}

// 默认启用持久化钳制（H-039）：模拟浏览器把 scrollTop 钳制在 [0, scrollHeight - clientHeight]，
// 且钳制本身不同步派发 scroll 事件；内容收缩后读到的钳制值即为新位置，内容再长回去也不会弹回原值。
function clampScrollTop(el: HTMLElement, targetGeometry: Geometry = geometry) {
  let value = el.scrollTop;
  const max = () => Math.max(0, targetGeometry.scrollHeight - targetGeometry.clientHeight);
  Object.defineProperty(el, "scrollTop", {
    configurable: true,
    get: () => {
      value = Math.min(value, max());
      return value;
    },
    set: (next: number) => {
      value = Math.min(Math.max(0, next), max());
    },
  });
}

function attachInnerGeometry(container: HTMLElement, scrollTop: number) {
  const inner = container.querySelector<HTMLElement>('[data-testid="inner"]');
  if (!inner) throw new Error("缺少内层滚动区");
  Object.defineProperty(inner, "scrollHeight", { configurable: true, get: () => 300 });
  Object.defineProperty(inner, "clientHeight", { configurable: true, get: () => 96 });
  inner.scrollTop = scrollTop;
  return inner;
}

function pinTo(container: HTMLElement) {
  const button = container.ownerDocument.querySelector<HTMLButtonElement>("button");
  if (!button) throw new Error("缺少回到底部按钮");
  button.click();
}

function userScrollTo(el: HTMLElement, top: number) {
  el.scrollTop = top;
  fireEvent.scroll(el);
}

// jsdom 不加载 Tailwind，补一条等价规则让 getComputedStyle 读到 overflow-y: auto。
const innerStyle = document.createElement("style");
innerStyle.textContent = ".overflow-y-auto { overflow-y: auto; }";
document.head.append(innerStyle);

beforeEach(() => {
  geometry.scrollHeight = 1000;
  geometry.clientHeight = 400;
  observers.length = 0;
  vi.stubGlobal("ResizeObserver", MockResizeObserver);
});

afterEach(() => {
  vi.unstubAllGlobals();
});

describe("useStickToBottom", () => {
  it("默认滚动夹具持久化钳制 scrollTop，内容收缩再长高不会弹回旧值", () => {
    const { container } = render(<Harness resetKey="s1" />);
    const el = scroller(container);
    expect(el.scrollTop).toBe(600);
    geometry.scrollHeight = 700;
    expect(el.scrollTop).toBe(300);
    geometry.scrollHeight = 1000;
    expect(el.scrollTop).toBe(300);
  });

  it("挂载时直接落到底部，展示最新一轮对话", () => {
    const { container } = render(<Harness resetKey="s1" />);
    expect(scroller(container).scrollTop).toBe(600);
  });

  it("停在底部时内容长高会自动跟随到新的底部", () => {
    const { container } = render(<Harness resetKey="s1" />);
    const el = scroller(container);

    geometry.scrollHeight = 1600;
    act(() => fireContentResize());
    expect(el.scrollTop).toBe(1200);
  });

  it("距底部在阈值内仍视为贴底，继续跟随", () => {
    const { container } = render(<Harness resetKey="s1" />);
    const el = scroller(container);

    userScrollTo(el, 1000 - 400 - 20);
    geometry.scrollHeight = 1300;
    act(() => fireContentResize());
    expect(el.scrollTop).toBe(900);
  });

  it("用户向上翻看历史后不再被拉回底部，回到底部后恢复跟随", () => {
    const { container } = render(<Harness resetKey="s1" />);
    const el = scroller(container);

    userScrollTo(el, 200);
    geometry.scrollHeight = 1600;
    act(() => fireContentResize());
    expect(el.scrollTop).toBe(200);

    userScrollTo(el, 1600 - 400);
    geometry.scrollHeight = 2000;
    act(() => fireContentResize());
    expect(el.scrollTop).toBe(1600);
  });

  it("内容长高后先派发的 scroll 事件（scrollTop 未减小）不会被误判为用户离开底部", () => {
    const { container } = render(<Harness resetKey="s1" />);
    const el = scroller(container);

    // 浏览器先在滚动步骤派发上一次程序滚动的 scroll 事件，此时布局已含新内容，距底变大但 scrollTop 没变。
    geometry.scrollHeight = 1600;
    fireEvent.scroll(el);
    act(() => fireContentResize());
    expect(el.scrollTop).toBe(1200);
  });

  it("滚动条拖动或键盘上翻（scrollTop 减小且离底超过阈值）解除跟随", () => {
    const { container } = render(<Harness resetKey="s1" />);
    const el = scroller(container);

    userScrollTo(el, 580);
    userScrollTo(el, 500);
    geometry.scrollHeight = 1600;
    act(() => fireContentResize());
    expect(el.scrollTop).toBe(500);
  });

  it("向上滚轮立即解除跟随，抢在下一次内容增长之前", () => {
    const { container } = render(<Harness resetKey="s1" />);
    const el = scroller(container);

    fireEvent.wheel(el, { deltaY: -40 });
    geometry.scrollHeight = 1600;
    act(() => fireContentResize());
    expect(el.scrollTop).toBe(600);
  });

  it("内层可滚区域还能向上滚时，冒泡上来的上滚滚轮不解除主画布跟随", () => {
    const { container, getByTestId } = render(<Harness resetKey="s1" />);
    const el = scroller(container);
    attachInnerGeometry(container, 120);

    fireEvent.wheel(getByTestId("inner-text"), { deltaY: -40 });
    geometry.scrollHeight = 1600;
    act(() => fireContentResize());
    expect(el.scrollTop).toBe(1200);
  });

  it("内层滚动区已在顶部时上滚会传递给主画布，照常解除跟随", () => {
    const { container, getByTestId } = render(<Harness resetKey="s1" />);
    const el = scroller(container);
    attachInnerGeometry(container, 0);

    fireEvent.wheel(getByTestId("inner-text"), { deltaY: -40 });
    geometry.scrollHeight = 1600;
    act(() => fireContentResize());
    expect(el.scrollTop).toBe(600);
  });

  it("手势锁定在内层：内层滚到顶后的上滚滚轮暂停跟随，主画布始终未动则静止后恢复贴底", () => {
    vi.useFakeTimers();
    try {
      const { container, getByTestId } = render(<Harness resetKey="s1" />);
      const el = scroller(container);
      attachInnerGeometry(container, 0);

      // 同一手势里内层已到顶，后续事件仍锁定在内层，主画布不动、不派发 scroll。
      fireEvent.wheel(getByTestId("inner-text"), { deltaY: -40 });
      act(() => vi.advanceTimersByTime(100));
      fireEvent.wheel(getByTestId("inner-text"), { deltaY: -40 });
      geometry.scrollHeight = 1600;
      act(() => fireContentResize());
      expect(el.scrollTop).toBe(600);

      // 每个新的上滚事件重新计时：首个事件的窗口已过，但手势仍在继续，跟随保持暂停。
      act(() => vi.advanceTimersByTime(WHEEL_SETTLE_MS - 50));
      expect(el.scrollTop).toBe(600);
      act(() => vi.advanceTimersByTime(50));
      expect(el.scrollTop).toBe(1200);
      geometry.scrollHeight = 2000;
      act(() => fireContentResize());
      expect(el.scrollTop).toBe(1600);
    } finally {
      vi.useRealTimers();
    }
  });

  it("滚轮后主画布确实上移（scroll 事件 scrollTop 减小），静止后不被拉回底部", () => {
    vi.useFakeTimers();
    try {
      const { container } = render(<Harness resetKey="s1" />);
      const el = scroller(container);

      fireEvent.wheel(el, { deltaY: -40 });
      userScrollTo(el, 500);
      act(() => vi.advanceTimersByTime(WHEEL_SETTLE_MS));
      geometry.scrollHeight = 1600;
      act(() => fireContentResize());
      expect(el.scrollTop).toBe(500);
    } finally {
      vi.useRealTimers();
    }
  });

  it("滚轮上翻已被 scroll 确认后，静止窗口内又往回滚到基线以下仍高于底部，不被当作手势锁定拉回", () => {
    vi.useFakeTimers();
    try {
      geometry.scrollHeight = 3000;
      const { container } = render(<Harness resetKey="s1" />);
      const el = scroller(container);
      expect(el.scrollTop).toBe(2600);

      fireEvent.wheel(el, { deltaY: -40 });
      userScrollTo(el, 2000);
      geometry.scrollHeight = 4000;
      act(() => fireContentResize());
      userScrollTo(el, 2700);
      act(() => vi.advanceTimersByTime(WHEEL_SETTLE_MS));
      expect(el.scrollTop).toBe(2700);
    } finally {
      vi.useRealTimers();
    }
  });

  it("合成器先滚动、scroll 事件早于 wheel 到达时，已确认的上翻不被定时器当作手势锁定拉回", () => {
    vi.useFakeTimers();
    try {
      const { container } = render(<Harness resetKey="s1" />);
      const el = scroller(container);

      userScrollTo(el, 500);
      fireEvent.wheel(el, { deltaY: -40 });
      act(() => vi.advanceTimersByTime(WHEEL_SETTLE_MS));
      geometry.scrollHeight = 1600;
      act(() => fireContentResize());
      expect(el.scrollTop).toBe(500);
    } finally {
      vi.useRealTimers();
    }
  });

  it("wheel 到达时 scrollTop 已被合成器更新、scroll 事件尚未派发，基线取最近已知位置，上翻仍被确认", () => {
    vi.useFakeTimers();
    try {
      const { container } = render(<Harness resetKey="s1" />);
      const el = scroller(container);

      el.scrollTop = 500;
      fireEvent.wheel(el, { deltaY: -40 });
      fireEvent.scroll(el);
      act(() => vi.advanceTimersByTime(WHEEL_SETTLE_MS));
      geometry.scrollHeight = 1600;
      act(() => fireContentResize());
      expect(el.scrollTop).toBe(500);
    } finally {
      vi.useRealTimers();
    }
  });

  it("滚轮暂停期间内容收缩钳制后又长高，迟到的钳制 scroll 不被确认为上翻，窗口结束后恢复贴底", () => {
    vi.useFakeTimers();
    try {
      geometry.scrollHeight = 1600;
      const { container, getByTestId } = render(<Harness resetKey="s1" />);
      const el = scroller(container);
      fireEvent.scroll(el);
      expect(el.scrollTop).toBe(1200);
      attachInnerGeometry(container, 0);

      // 手势锁定在已到顶的内层，进入暂停；窗口内步骤收起，scrollTop 被钳到 900，钳制的 scroll 排到下一帧。
      fireEvent.wheel(getByTestId("inner-text"), { deltaY: -40 });
      geometry.scrollHeight = 1300;
      expect(el.scrollTop).toBe(900);
      act(() => fireContentResize());
      // 派发前又到达增量，内容长到 1400。
      geometry.scrollHeight = 1400;
      fireEvent.scroll(el);
      act(() => fireContentResize());
      act(() => vi.advanceTimersByTime(WHEEL_SETTLE_MS));
      geometry.scrollHeight = 1800;
      act(() => fireContentResize());
      expect(el.scrollTop).toBe(1400);
    } finally {
      vi.useRealTimers();
    }
  });

  it("滚轮暂停期间用户真实上翻离底较远，即使 RO 先于其 scroll 事件执行，基线也不被下调，上翻仍被确认", () => {
    vi.useFakeTimers();
    try {
      geometry.scrollHeight = 1600;
      const { container } = render(<Harness resetKey="s1" />);
      const el = scroller(container);
      fireEvent.scroll(el);

      fireEvent.wheel(el, { deltaY: -40 });
      el.scrollTop = 500;
      geometry.scrollHeight = 1700;
      act(() => fireContentResize());
      fireEvent.scroll(el);
      act(() => vi.advanceTimersByTime(WHEEL_SETTLE_MS));
      expect(el.scrollTop).toBe(500);
    } finally {
      vi.useRealTimers();
    }
  });

  it("滚轮暂停窗口内发送消息（pinToBottom）清除旧基线，随后真实上翻不被定时器拉回", () => {
    vi.useFakeTimers();
    try {
      const { container, getByTestId } = render(<Harness resetKey="s1" />);
      const el = scroller(container);
      attachInnerGeometry(container, 0);

      fireEvent.wheel(getByTestId("inner-text"), { deltaY: -40 });
      geometry.scrollHeight = 2400;
      act(() => pinTo(container));
      expect(el.scrollTop).toBe(2000);
      fireEvent.wheel(el, { deltaY: -40 });
      userScrollTo(el, 1400);
      act(() => vi.advanceTimersByTime(WHEEL_SETTLE_MS));
      geometry.scrollHeight = 2800;
      act(() => fireContentResize());
      expect(el.scrollTop).toBe(1400);
    } finally {
      vi.useRealTimers();
    }
  });

  it("滚轮暂停期间主画布卸载（切到设置页），待确认定时器随之取消，不再滚动已卸载的容器", () => {
    vi.useFakeTimers();
    try {
      const { container, rerender } = render(<Harness resetKey="s1" />);
      const el = scroller(container);

      fireEvent.wheel(el, { deltaY: -40 });
      rerender(<Harness resetKey="s1" mounted={false} />);
      geometry.scrollHeight = 1600;
      act(() => vi.advanceTimersByTime(WHEEL_SETTLE_MS));
      expect(el.scrollTop).toBe(600);
    } finally {
      vi.useRealTimers();
    }
  });

  it("主画布尚未溢出（scrollTop 为 0）时上滚不解除跟随，内容超出一屏后照常跟随", () => {
    geometry.scrollHeight = 400;
    const { container } = render(<Harness resetKey="s1" />);
    const el = scroller(container);
    expect(el.scrollTop).toBe(0);

    fireEvent.wheel(el, { deltaY: -40 });
    geometry.scrollHeight = 1600;
    act(() => fireContentResize());
    expect(el.scrollTop).toBe(1200);
  });

  it("用户先拖到接近底部再上翻（位置高于上次程序滚动值）仍解除跟随", () => {
    const { container } = render(<Harness resetKey="s1" />);
    const el = scroller(container);

    // 挂载时程序滚动停在 600；内容已长到 3000 但 RO 未触发，用户直接拖到距底 10px。
    geometry.scrollHeight = 3000;
    userScrollTo(el, 2590);
    userScrollTo(el, 2000);
    geometry.scrollHeight = 3500;
    act(() => fireContentResize());
    expect(el.scrollTop).toBe(2000);
  });

  it("内容收缩被钳制后又长高，迟到的钳制 scroll 事件不误解除跟随", () => {
    geometry.scrollHeight = 1600;
    const { container } = render(<Harness resetKey="s1" />);
    const el = scroller(container);
    fireEvent.scroll(el);
    expect(el.scrollTop).toBe(1200);

    // 步骤收起：高度减少 300，scrollTop 被钳到 900，钳制产生的 scroll 事件排到下一帧。
    geometry.scrollHeight = 1300;
    act(() => fireContentResize());
    expect(el.scrollTop).toBe(900);
    // 派发前又到达增量，内容再长 100px。
    geometry.scrollHeight = 1400;
    fireEvent.scroll(el);
    act(() => fireContentResize());
    expect(el.scrollTop).toBe(1000);
  });

  it("向下滚轮不解除跟随", () => {
    const { container } = render(<Harness resetKey="s1" />);
    const el = scroller(container);

    fireEvent.wheel(el, { deltaY: 40 });
    geometry.scrollHeight = 1600;
    act(() => fireContentResize());
    expect(el.scrollTop).toBe(1200);
  });

  it("切换会话时重新贴底并滚到底部", () => {
    const { container, rerender } = render(<Harness resetKey="s1" />);
    const el = scroller(container);

    userScrollTo(el, 100);
    geometry.scrollHeight = 3000;
    rerender(<Harness resetKey="s2" />);
    expect(el.scrollTop).toBe(2600);

    geometry.scrollHeight = 3500;
    act(() => fireContentResize());
    expect(el.scrollTop).toBe(3100);
  });

  it("pinToBottom 让翻看历史的用户在发送后回到底部并恢复跟随", () => {
    const { container } = render(<Harness resetKey="s1" />);
    const el = scroller(container);

    userScrollTo(el, 100);
    fireEvent.click(screen.getByRole("button", { name: "回到底部" }));
    expect(el.scrollTop).toBe(600);

    geometry.scrollHeight = 1800;
    act(() => fireContentResize());
    expect(el.scrollTop).toBe(1400);
  });

  it("滚动容器卸载后重新挂载（设置页返回）会重新贴底并恢复跟随", () => {
    const { container, rerender } = render(<Harness resetKey="s1" />);
    userScrollTo(scroller(container), 100);

    rerender(<Harness resetKey="s1" mounted={false} />);
    expect(observers).toHaveLength(0);

    geometry.scrollHeight = 2400;
    rerender(<Harness resetKey="s1" />);
    const el = scroller(container);
    expect(el.scrollTop).toBe(2000);

    geometry.scrollHeight = 2600;
    act(() => fireContentResize());
    expect(el.scrollTop).toBe(2200);

    userScrollTo(el, 300);
    geometry.scrollHeight = 2800;
    act(() => fireContentResize());
    expect(el.scrollTop).toBe(300);
  });

  it("缺少 ResizeObserver 时不抛错，仍在挂载时贴底", () => {
    vi.unstubAllGlobals();
    vi.stubGlobal("ResizeObserver", undefined);
    const { container } = render(<Harness resetKey="s1" />);
    expect(scroller(container).scrollTop).toBe(600);
    expect(isAtBottomFlag(container)).toBe(true);
  });

  it("离开底部时 isAtBottom 切为 false，连续上翻不重复渲染，滚回底部与 pinToBottom 恢复 true", () => {
    const snapshots: { isAtBottom: boolean; scrollRef: unknown; contentRef: unknown; pinToBottom: unknown }[] = [];
    const { container } = render(<Harness resetKey="s1" onRender={(s) => snapshots.push(s)} />);
    const el = scroller(container);
    expect(isAtBottomFlag(container)).toBe(true);
    const initialRenders = snapshots.length;

    userScrollTo(el, 200);
    expect(isAtBottomFlag(container)).toBe(false);
    expect(snapshots.length).toBe(initialRenders + 1);

    // 连续向上/向下滚动但仍离底超过阈值，不应触发额外重渲染。
    userScrollTo(el, 150);
    userScrollTo(el, 100);
    userScrollTo(el, 300);
    expect(isAtBottomFlag(container)).toBe(false);
    expect(snapshots.length).toBe(initialRenders + 1);

    // 滚回距底阈值内恢复 true。
    userScrollTo(el, 1000 - 400 - 20);
    expect(isAtBottomFlag(container)).toBe(true);
    expect(snapshots.length).toBe(initialRenders + 2);

    // 再次上翻后点击 pinToBottom 立即恢复 true 并重新跟随增长，且回调引用保持稳定。
    userScrollTo(el, 100);
    expect(isAtBottomFlag(container)).toBe(false);
    act(() => pinTo(container));
    expect(isAtBottomFlag(container)).toBe(true);
    expect(el.scrollTop).toBe(600);
    geometry.scrollHeight = 1500;
    act(() => fireContentResize());
    expect(el.scrollTop).toBe(1100);
    expect(isAtBottomFlag(container)).toBe(true);

    const first = snapshots[0];
    expect(snapshots.every((s) => s.scrollRef === first?.scrollRef)).toBe(true);
    expect(snapshots.every((s) => s.contentRef === first?.contentRef)).toBe(true);
    expect(snapshots.every((s) => s.pinToBottom === first?.pinToBottom)).toBe(true);
  });

  it("滚轮暂停确认窗口内（手势锁定、主画布未动）isAtBottom 保持 true 不误闪，确认上移后才切为 false", () => {
    vi.useFakeTimers();
    try {
      const { container, getByTestId } = render(<Harness resetKey="s1" />);
      const el = scroller(container);
      fireEvent.scroll(el);
      expect(el.scrollTop).toBe(600);
      attachInnerGeometry(container, 0);

      // 内层已到顶时上滚进入 150ms 暂停窗口，主画布未动期间即使内容长高使距底 > 32px，isAtBottom 也不应闪烁。
      fireEvent.wheel(getByTestId("inner-text"), { deltaY: -40 });
      expect(isAtBottomFlag(container)).toBe(true);
      geometry.scrollHeight = 1400;
      act(() => fireContentResize());
      expect(el.scrollHeight - el.scrollTop - el.clientHeight).toBe(400);
      expect(isAtBottomFlag(container)).toBe(true);

      act(() => vi.advanceTimersByTime(WHEEL_SETTLE_MS));
      expect(isAtBottomFlag(container)).toBe(true);
      expect(el.scrollTop).toBe(1000);

      // 真实上翻：scroll 确认后立即切为 false。
      fireEvent.wheel(el, { deltaY: -40 });
      expect(isAtBottomFlag(container)).toBe(true);
      userScrollTo(el, 400);
      expect(isAtBottomFlag(container)).toBe(false);
    } finally {
      vi.useRealTimers();
    }
  });

  it("滚轮暂停窗口内经收缩钳制恢复贴底时清除旧基线，随后增长并上翻立即显出按钮且不被拉回", () => {
    vi.useFakeTimers();
    try {
      geometry.scrollHeight = 1600;
      const { container, getByTestId } = render(<Harness resetKey="s1" />);
      const el = scroller(container);
      fireEvent.scroll(el);
      expect(el.scrollTop).toBe(1200);
      attachInnerGeometry(container, 0);

      // 进入暂停窗口后步骤收折把 scrollTop 钳到 900，RO 下调基线至 900，迟到的 scroll 见距底 0 恢复贴底并必须清除旧基线。
      fireEvent.wheel(getByTestId("inner-text"), { deltaY: -40 });
      geometry.scrollHeight = 1300;
      expect(el.scrollTop).toBe(900);
      act(() => fireContentResize());
      fireEvent.scroll(el);
      expect(isAtBottomFlag(container)).toBe(true);

      // 流式长高至 1800（贴底滚到 1400），窗口尚未过期时用户真实上翻到 1200（>900 且距底 200px>32px）。
      geometry.scrollHeight = 1800;
      act(() => fireContentResize());
      expect(el.scrollTop).toBe(1400);
      fireEvent.wheel(el, { deltaY: -40 });
      userScrollTo(el, 1200);
      expect(isAtBottomFlag(container)).toBe(false);

      act(() => vi.advanceTimersByTime(WHEEL_SETTLE_MS));
      expect(el.scrollTop).toBe(1200);
      expect(isAtBottomFlag(container)).toBe(false);
    } finally {
      vi.useRealTimers();
    }
  });

  it("滚轮暂停期间收缩钳制下调基线，迟到的钳制 scroll 不让 isAtBottom 误闪", () => {
    vi.useFakeTimers();
    try {
      geometry.scrollHeight = 1600;
      const { container, getByTestId } = render(<Harness resetKey="s1" />);
      const el = scroller(container);
      fireEvent.scroll(el);
      attachInnerGeometry(container, 0);

      fireEvent.wheel(getByTestId("inner-text"), { deltaY: -40 });
      geometry.scrollHeight = 1300;
      expect(el.scrollTop).toBe(900);
      act(() => fireContentResize());
      geometry.scrollHeight = 1400;
      fireEvent.scroll(el);
      expect(isAtBottomFlag(container)).toBe(true);

      act(() => vi.advanceTimersByTime(WHEEL_SETTLE_MS));
      expect(isAtBottomFlag(container)).toBe(true);
      expect(el.scrollTop).toBe(1000);
    } finally {
      vi.useRealTimers();
    }
  });

  it("滚轮暂停窗口到期时主画布已低于基线且离底超过阈值（无 scroll 事件），isAtBottom 切为 false", () => {
    vi.useFakeTimers();
    try {
      const { container } = render(<Harness resetKey="s1" />);
      const el = scroller(container);
      expect(isAtBottomFlag(container)).toBe(true);

      fireEvent.wheel(el, { deltaY: -40 });
      expect(isAtBottomFlag(container)).toBe(true);
      el.scrollTop = 200;
      act(() => vi.advanceTimersByTime(WHEEL_SETTLE_MS));
      expect(isAtBottomFlag(container)).toBe(false);
    } finally {
      vi.useRealTimers();
    }
  });

  it("切换会话与重挂后 isAtBottom 重置为 true", () => {
    const { container, rerender } = render(<Harness resetKey="s1" />);
    userScrollTo(scroller(container), 100);
    expect(isAtBottomFlag(container)).toBe(false);

    rerender(<Harness resetKey="s2" />);
    expect(isAtBottomFlag(container)).toBe(true);

    userScrollTo(scroller(container), 100);
    expect(isAtBottomFlag(container)).toBe(false);
    rerender(<Harness resetKey="s2" mounted={false} />);
    rerender(<Harness resetKey="s2" mounted={true} />);
    expect(isAtBottomFlag(container)).toBe(true);
  });

  it("解除跟随后内容收折或容器变高使距底落入阈值内，isAtBottom 恢复 true；再度长高时重回 false 且不拉回底", () => {
    const { container } = render(<Harness resetKey="s1" />);
    const el = scroller(container);
    fireEvent.scroll(el);

    userScrollTo(el, 200);
    expect(isAtBottomFlag(container)).toBe(false);

    // 内容收折，最大 scrollTop 恰为 200（scrollTop 未变化，不会派发 scroll 事件）。
    geometry.scrollHeight = 600;
    act(() => fireContentResize());
    expect(isAtBottomFlag(container)).toBe(true);

    // 之后内容再度长高：用户此前已解除跟随，视图停在 200 不被强拉回底，isAtBottom 重新切为 false。
    geometry.scrollHeight = 1100;
    act(() => fireContentResize());
    expect(el.scrollTop).toBe(200);
    expect(isAtBottomFlag(container)).toBe(false);

    // 窗口变高使滚动容器 clientHeight 足以覆盖剩余内容：仅触发滚动容器自身 RO 即隐藏按钮。
    geometry.clientHeight = 900;
    act(() => fireResizeFor(el));
    expect(isAtBottomFlag(container)).toBe(true);
  });

  it("解除跟随后先收折隐藏按钮，再度长高且在 RO 前先触发向下 scroll 时立即重显按钮且保持未贴底", () => {
    const { container } = render(<Harness resetKey="s1" />);
    const el = scroller(container);
    fireEvent.scroll(el);

    userScrollTo(el, 200);
    expect(isAtBottomFlag(container)).toBe(false);

    // 收折使距底落入阈值内，按钮隐藏但 pinnedRef 仍保持 false。
    geometry.scrollHeight = 600;
    act(() => fireContentResize());
    expect(isAtBottomFlag(container)).toBe(true);

    // 内容再度长高至 1100，在 RO 触发前用户略微向下滚到 250（distance=450>32 且 top > lastTopRef）。
    geometry.scrollHeight = 1100;
    userScrollTo(el, 250);
    expect(isAtBottomFlag(container)).toBe(false);

    // 后续内容继续增长仍停在 250，不强行拉回底部。
    geometry.scrollHeight = 1500;
    act(() => fireContentResize());
    expect(el.scrollTop).toBe(250);
    expect(isAtBottomFlag(container)).toBe(false);
  });

  it("贴底态下窗口变矮（仅滚动容器 RO 触发）时继续保持贴底", () => {
    geometry.scrollHeight = 1600;
    geometry.clientHeight = 600;
    const { container } = render(<Harness resetKey="s1" />);
    const el = scroller(container);
    expect(el.scrollTop).toBe(1000);

    geometry.clientHeight = 400;
    act(() => fireResizeFor(el));
    expect(el.scrollTop).toBe(1200);
    expect(isAtBottomFlag(container)).toBe(true);
  });

  it("祖先 hidden（display: none 导致尺寸归零）恢复可见时保留未贴底阅读位与贴底跟随态", () => {
    const { container } = render(<Harness resetKey="s1" />);
    const el = scroller(container);

    // 1. 未贴底态上翻至 200 后切入隐藏（0×0）：忽略 0×0 归零，恢复可见后还原至 200 且仍为未贴底。
    userScrollTo(el, 200);
    expect(isAtBottomFlag(container)).toBe(false);

    geometry.scrollHeight = 0;
    geometry.clientHeight = 0;
    fireEvent.scroll(el);
    act(() => fireResizeFor(el));
    expect(isAtBottomFlag(container)).toBe(false);

    geometry.scrollHeight = 1000;
    geometry.clientHeight = 400;
    act(() => fireResizeFor(el));
    expect(el.scrollTop).toBe(200);
    expect(isAtBottomFlag(container)).toBe(false);

    // 2. 贴底态下切入隐藏且期间内容长高，恢复可见后继续落底。
    act(() => pinTo(container));
    expect(el.scrollTop).toBe(600);
    geometry.scrollHeight = 0;
    geometry.clientHeight = 0;
    act(() => fireResizeFor(el));
    geometry.scrollHeight = 1600;
    geometry.clientHeight = 400;
    act(() => fireResizeFor(el));
    expect(el.scrollTop).toBe(1200);
    expect(isAtBottomFlag(container)).toBe(true);
  });
});
