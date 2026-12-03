import { fireEvent, render, screen } from "@testing-library/react";
import { useRef } from "react";
import { afterEach, describe, expect, it, vi } from "vitest";

import { useAutoResizeTextarea } from "./use-auto-resize-textarea";

function TextareaHarness({ value }: { value: string }) {
  const ref = useRef<HTMLTextAreaElement>(null);
  useAutoResizeTextarea(ref, value);
  return <textarea ref={ref} aria-label="输入" value={value} readOnly />;
}

describe("useAutoResizeTextarea", () => {
  afterEach(() => {
    vi.restoreAllMocks();
  });

  it("随内容同步 scrollHeight，超出计算态 maxHeight 时封顶并保留内部滚动", () => {
    let mockScrollHeight = 72;
    let mockMaxHeight = "140px";

    vi.spyOn(window, "getComputedStyle").mockImplementation(
      () => ({ maxHeight: mockMaxHeight }) as CSSStyleDeclaration,
    );

    const { rerender } = render(<TextareaHarness value="第一行\n第二行" />);
    const textarea = screen.getByLabelText("输入") as HTMLTextAreaElement;
    Object.defineProperty(textarea, "scrollHeight", {
      configurable: true,
      get: () => mockScrollHeight,
    });

    // 触发一次值更新使 Hook 读到 mock scrollHeight。
    rerender(<TextareaHarness value="第一行\n第二行\n第三行" />);
    expect(textarea.style.height).toBe("72px");

    // 超过 maxHeight（140px）时封顶在 140px。
    mockScrollHeight = 260;
    rerender(<TextareaHarness value={"超长内容\n".repeat(12)} />);
    expect(textarea.style.height).toBe("140px");

    // 窗口缩小导致计算态 maxHeight 变小（例如 22vh = 123px）时，resize 后同步收敛。
    mockMaxHeight = "123px";
    fireEvent(window, new Event("resize"));
    expect(textarea.style.height).toBe("123px");

    // 清空后 scrollHeight 回落（或在无布局环境下为 0）时正确恢复。
    mockScrollHeight = 0;
    rerender(<TextareaHarness value="" />);
    expect(textarea.style.height).toBe("");
  });
});
