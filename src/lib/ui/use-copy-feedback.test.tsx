import { act, render, screen } from "@testing-library/react";
import { afterEach, describe, expect, it, vi } from "vitest";

import { useCopyFeedback } from "./use-copy-feedback";

function CopyHarness({ text, resetMs }: { text: string; resetMs?: number }) {
  const { copied, copy } = useCopyFeedback(resetMs);
  return (
    <button type="button" onClick={() => void copy(text)}>
      {copied ? "已复制" : "复制"}
    </button>
  );
}

describe("useCopyFeedback", () => {
  afterEach(() => {
    vi.useRealTimers();
    vi.restoreAllMocks();
  });

  it("复制成功后切为已复制并在 resetMs 后复位，重复点击延长计时", async () => {
    vi.useFakeTimers();
    const writeText = vi.fn().mockResolvedValue(undefined);
    Object.defineProperty(navigator, "clipboard", {
      value: { writeText },
      configurable: true,
    });

    render(<CopyHarness text="hello" resetMs={1000} />);
    const button = screen.getByRole("button", { name: "复制" });

    await act(async () => {
      button.click();
    });
    expect(writeText).toHaveBeenCalledWith("hello");
    expect(button.textContent).toBe("已复制");

    act(() => {
      vi.advanceTimersByTime(700);
    });
    expect(button.textContent).toBe("已复制");

    // 第二次复制应重置倒计时而非按第一次计时提前复位。
    await act(async () => {
      button.click();
    });
    act(() => {
      vi.advanceTimersByTime(700);
    });
    expect(button.textContent).toBe("已复制");

    act(() => {
      vi.advanceTimersByTime(300);
    });
    expect(button.textContent).toBe("复制");
  });

  it("剪贴板不可用或拒绝写入时静默保持未复制状态", async () => {
    Object.defineProperty(navigator, "clipboard", {
      value: { writeText: vi.fn().mockRejectedValue(new Error("denied")) },
      configurable: true,
    });

    render(<CopyHarness text="secret" />);
    const button = screen.getByRole("button", { name: "复制" });
    await act(async () => {
      button.click();
    });
    expect(button.textContent).toBe("复制");

    Object.defineProperty(navigator, "clipboard", {
      value: undefined,
      configurable: true,
    });
    await act(async () => {
      button.click();
    });
    expect(button.textContent).toBe("复制");
  });
});
