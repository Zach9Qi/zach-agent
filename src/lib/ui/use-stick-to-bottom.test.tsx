import { act, fireEvent, render, screen } from "@testing-library/react";
import { useCallback } from "react";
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

function attachGeometry(el: HTMLElement, geometry: Geometry) {
  Object.defineProperty(el, "scrollHeight", { configurable: true, get: () => geometry.scrollHeight });
  Object.defineProperty(el, "clientHeight", { configurable: true, get: () => geometry.clientHeight });
}

const geometry: Geometry = { scrollHeight: 1000, clientHeight: 400 };

function Harness({ resetKey, mounted = true }: { resetKey: string; mounted?: boolean }) {
  const { scrollRef, contentRef, pinToBottom } = useStickToBottom(resetKey);
  const attachScroller = useCallback(
    (el: HTMLDivElement | null) => {
      if (el) attachGeometry(el, geometry);
      return scrollRef(el);
    },
    [scrollRef],
  );
  return (
    <>
      <button type="button" onClick={pinToBottom}>
        回到底部
      </button>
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

function scroller(container: HTMLElement): HTMLElement {
  const el = container.querySelector<HTMLElement>('[data-testid="scroller"]');
  if (!el) throw new Error("缺少滚动容器");
  return el;
}

// 模拟浏览器把 scrollTop 钳制在 [0, scrollHeight - clientHeight]，且钳制本身不同步派发 scroll 事件。
// 钳制结果持久化：内容收缩后读到的钳制值即为新位置，内容再长回去也不会弹回原值（与浏览器一致）。
function clampScrollTop(el: HTMLElement) {
  let value = el.scrollTop;
  const max = () => Math.max(0, geometry.scrollHeight - geometry.clientHeight);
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
  it("挂载时直接落到底部，展示最新一轮对话", () => {
    const { container } = render(<Harness resetKey="s1" />);
    expect(scroller(container).scrollTop).toBe(1000);
  });

  it("停在底部时内容长高会自动跟随到新的底部", () => {
    const { container } = render(<Harness resetKey="s1" />);
    const el = scroller(container);

    geometry.scrollHeight = 1600;
    act(() => fireContentResize());
    expect(el.scrollTop).toBe(1600);
  });

  it("距底部在阈值内仍视为贴底，继续跟随", () => {
    const { container } = render(<Harness resetKey="s1" />);
    const el = scroller(container);

    userScrollTo(el, 1000 - 400 - 20);
    geometry.scrollHeight = 1300;
    act(() => fireContentResize());
    expect(el.scrollTop).toBe(1300);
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
    expect(el.scrollTop).toBe(2000);
  });

  it("内容长高后先派发的 scroll 事件（scrollTop 未减小）不会被误判为用户离开底部", () => {
    const { container } = render(<Harness resetKey="s1" />);
    const el = scroller(container);

    // 浏览器先在滚动步骤派发上一次程序滚动的 scroll 事件，此时布局已含新内容，距底变大但 scrollTop 没变。
    geometry.scrollHeight = 1600;
    fireEvent.scroll(el);
    act(() => fireContentResize());
    expect(el.scrollTop).toBe(1600);
  });

  it("滚动条拖动或键盘上翻（scrollTop 减小且离底超过阈值）解除跟随", () => {
    const { container } = render(<Harness resetKey="s1" />);
    const el = scroller(container);

    userScrollTo(el, 900);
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
    expect(el.scrollTop).toBe(1000);
  });

  it("内层可滚区域还能向上滚时，冒泡上来的上滚滚轮不解除主画布跟随", () => {
    const { container, getByTestId } = render(<Harness resetKey="s1" />);
    const el = scroller(container);
    attachInnerGeometry(container, 120);

    fireEvent.wheel(getByTestId("inner-text"), { deltaY: -40 });
    geometry.scrollHeight = 1600;
    act(() => fireContentResize());
    expect(el.scrollTop).toBe(1600);
  });

  it("内层滚动区已在顶部时上滚会传递给主画布，照常解除跟随", () => {
    const { container, getByTestId } = render(<Harness resetKey="s1" />);
    const el = scroller(container);
    attachInnerGeometry(container, 0);

    fireEvent.wheel(getByTestId("inner-text"), { deltaY: -40 });
    geometry.scrollHeight = 1600;
    act(() => fireContentResize());
    expect(el.scrollTop).toBe(1000);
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
      expect(el.scrollTop).toBe(1000);

      // 每个新的上滚事件重新计时：首个事件的窗口已过，但手势仍在继续，跟随保持暂停。
      act(() => vi.advanceTimersByTime(WHEEL_SETTLE_MS - 50));
      expect(el.scrollTop).toBe(1000);
      act(() => vi.advanceTimersByTime(50));
      expect(el.scrollTop).toBe(1600);
      geometry.scrollHeight = 2000;
      act(() => fireContentResize());
      expect(el.scrollTop).toBe(2000);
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
      clampScrollTop(el);
      act(() => pinTo(container));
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
      clampScrollTop(el);
      act(() => pinTo(container));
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
      clampScrollTop(el);
      act(() => pinTo(container));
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
      expect(el.scrollTop).toBe(2400);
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
      expect(el.scrollTop).toBe(1000);
    } finally {
      vi.useRealTimers();
    }
  });

  it("主画布尚未溢出（scrollTop 为 0）时上滚不解除跟随，内容超出一屏后照常跟随", () => {
    geometry.scrollHeight = 400;
    const { container } = render(<Harness resetKey="s1" />);
    const el = scroller(container);
    clampScrollTop(el);
    expect(el.scrollTop).toBe(0);

    fireEvent.wheel(el, { deltaY: -40 });
    geometry.scrollHeight = 1600;
    act(() => fireContentResize());
    expect(el.scrollTop).toBe(1200);
  });

  it("用户先拖到接近底部再上翻（位置高于上次程序滚动值）仍解除跟随", () => {
    const { container } = render(<Harness resetKey="s1" />);
    const el = scroller(container);

    // 挂载时程序滚动停在 1000；内容已长到 3000 但 RO 未触发，用户直接拖到距底 10px。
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
    clampScrollTop(el);
    act(() => pinTo(container));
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
    expect(el.scrollTop).toBe(1600);
  });

  it("切换会话时重新贴底并滚到底部", () => {
    const { container, rerender } = render(<Harness resetKey="s1" />);
    const el = scroller(container);

    userScrollTo(el, 100);
    geometry.scrollHeight = 3000;
    rerender(<Harness resetKey="s2" />);
    expect(el.scrollTop).toBe(3000);

    geometry.scrollHeight = 3500;
    act(() => fireContentResize());
    expect(el.scrollTop).toBe(3500);
  });

  it("pinToBottom 让翻看历史的用户在发送后回到底部并恢复跟随", () => {
    const { container } = render(<Harness resetKey="s1" />);
    const el = scroller(container);

    userScrollTo(el, 100);
    fireEvent.click(screen.getByRole("button", { name: "回到底部" }));
    expect(el.scrollTop).toBe(1000);

    geometry.scrollHeight = 1800;
    act(() => fireContentResize());
    expect(el.scrollTop).toBe(1800);
  });

  it("滚动容器卸载后重新挂载（设置页返回）会重新贴底并恢复跟随", () => {
    const { container, rerender } = render(<Harness resetKey="s1" />);
    userScrollTo(scroller(container), 100);

    rerender(<Harness resetKey="s1" mounted={false} />);
    expect(observers).toHaveLength(0);

    geometry.scrollHeight = 2400;
    rerender(<Harness resetKey="s1" />);
    const el = scroller(container);
    expect(el.scrollTop).toBe(2400);

    geometry.scrollHeight = 2600;
    act(() => fireContentResize());
    expect(el.scrollTop).toBe(2600);

    userScrollTo(el, 300);
    geometry.scrollHeight = 2800;
    act(() => fireContentResize());
    expect(el.scrollTop).toBe(300);
  });

  it("缺少 ResizeObserver 时不抛错，仍在挂载时贴底", () => {
    vi.unstubAllGlobals();
    vi.stubGlobal("ResizeObserver", undefined);
    const { container } = render(<Harness resetKey="s1" />);
    expect(scroller(container).scrollTop).toBe(1000);
  });
});
