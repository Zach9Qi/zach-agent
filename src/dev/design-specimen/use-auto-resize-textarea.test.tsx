import { fireEvent, render, screen } from "@testing-library/react";
import { useRef } from "react";
import { afterEach, describe, expect, it, vi } from "vitest";

import { useAutoResizeTextarea } from "./use-auto-resize-textarea";

function TextareaHarness({ value }: { value: string }) {
  const ref = useRef<HTMLTextAreaElement>(null);
  useAutoResizeTextarea(ref, value);
  return <textarea ref={ref} aria-label="输入" value={value} readOnly />;
}

// 真实浏览器中，读取 scrollHeight 时若未先重置 style.height = "auto"，返回值为 max(内容高度, 当前内联高度)。
function installRealisticScrollHeight(textarea: HTMLTextAreaElement, getContentHeight: () => number) {
  Object.defineProperty(textarea, "scrollHeight", {
    configurable: true,
    get: () => {
      const contentHeight = getContentHeight();
      const inlineHeight = textarea.style.height;
      if (!inlineHeight || inlineHeight === "auto") {
        return contentHeight;
      }
      const parsed = Number.parseFloat(inlineHeight);
      return Number.isFinite(parsed) ? Math.max(contentHeight, parsed) : contentHeight;
    },
  });
}

describe("useAutoResizeTextarea", () => {
  afterEach(() => {
    vi.restoreAllMocks();
    vi.unstubAllGlobals();
  });

  it("随内容同步 scrollHeight、超限封顶、窗口 resize 同步，并在清空后先重置 auto 再真实回缩至单行高度", () => {
    let contentHeight = 72;
    let mockMaxHeight = "140px";

    vi.spyOn(window, "getComputedStyle").mockImplementation(
      () => ({ maxHeight: mockMaxHeight }) as CSSStyleDeclaration,
    );

    const { rerender } = render(<TextareaHarness value="第一行\n第二行" />);
    const textarea = screen.getByLabelText("输入") as HTMLTextAreaElement;
    installRealisticScrollHeight(textarea, () => contentHeight);

    // 1. 多行内容自动撑高至 72px。
    rerender(<TextareaHarness value="第一行\n第二行\n第三行" />);
    expect(textarea.style.height).toBe("72px");

    // 2. 超过 maxHeight（140px）时封顶在 140px。
    contentHeight = 260;
    rerender(<TextareaHarness value={"超长内容\n".repeat(12)} />);
    expect(textarea.style.height).toBe("140px");

    // 3. 窗口缩小导致计算态 maxHeight 变小（例如 22vh = 123px）时，resize 后同步收敛。
    mockMaxHeight = "123px";
    fireEvent(window, new Event("resize"));
    expect(textarea.style.height).toBe("123px");

    // 4. 清空草稿后内容高度回到 44px：只有先执行 style.height = "auto" 才能摆脱 123px 内联高度并真实回缩到 44px。
    contentHeight = 44;
    rerender(<TextareaHarness value="" />);
    expect(textarea.style.height).toBe("44px");
  });

  it("jsdom 无布局环境（scrollHeight 为 0）时清空内联 height，交由 CSS min-h 兜底", () => {
    vi.spyOn(window, "getComputedStyle").mockImplementation(
      () => ({ maxHeight: "140px" }) as CSSStyleDeclaration,
    );

    const { rerender } = render(<TextareaHarness value="测试" />);
    const textarea = screen.getByLabelText("输入") as HTMLTextAreaElement;
    Object.defineProperty(textarea, "scrollHeight", {
      configurable: true,
      get: () => 0,
    });

    rerender(<TextareaHarness value="再次更新" />);
    expect(textarea.style.height).toBe("");
  });

  it("ResizeObserver 仅在元素宽度变化（如侧栏收折/展开）时重新同步高度，纯高度变化不重复触发", () => {
    let contentHeight = 72;
    const observerState: { callback: ResizeObserverCallback | null } = { callback: null };
    const disconnect = vi.fn();

    class MockResizeObserver {
      constructor(cb: ResizeObserverCallback) {
        observerState.callback = cb;
      }
      observe() {}
      unobserve() {}
      disconnect = disconnect;
    }

    vi.stubGlobal("ResizeObserver", MockResizeObserver);
    vi.spyOn(window, "getComputedStyle").mockImplementation(
      () => ({ maxHeight: "140px" }) as CSSStyleDeclaration,
    );

    const { rerender, unmount } = render(<TextareaHarness value="长单段文本" />);
    const textarea = screen.getByLabelText("输入") as HTMLTextAreaElement;
    installRealisticScrollHeight(textarea, () => contentHeight);

    rerender(<TextareaHarness value="长单段文本测试" />);
    expect(textarea.style.height).toBe("72px");

    const emitResize = (width: number, height: number) => {
      observerState.callback?.(
        [{ contentRect: { width, height } } as ResizeObserverEntry],
        {} as ResizeObserver,
      );
    };

    // 首次回调仅记录基准宽度 604px，不改变高度。
    emitResize(604, 72);
    expect(textarea.style.height).toBe("72px");

    // 仅高度变化而宽度未变时，不触发同步。
    contentHeight = 96;
    emitResize(604, 96);
    expect(textarea.style.height).toBe("72px");

    // 侧栏展开导致宽度缩至 556px 时，触发同步并随文本折行撑高到 96px。
    emitResize(556, 72);
    expect(textarea.style.height).toBe("96px");

    unmount();
    expect(disconnect).toHaveBeenCalledOnce();
  });
});
