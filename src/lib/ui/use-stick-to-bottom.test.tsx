import { act, fireEvent, render, screen } from "@testing-library/react";
import { useCallback } from "react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

import { useStickToBottom } from "./use-stick-to-bottom";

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
          <div ref={contentRef}>content</div>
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

function userScrollTo(el: HTMLElement, top: number) {
  el.scrollTop = top;
  fireEvent.scroll(el);
}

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
