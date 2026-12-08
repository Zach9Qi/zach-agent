import { afterEach, describe, expect, it, vi } from "vitest";

import { attachScrollbarActivity } from "./scrollbar-activity";

describe("attachScrollbarActivity", () => {
  afterEach(() => {
    vi.useRealTimers();
    document.body.innerHTML = "";
    document.documentElement.removeAttribute("data-scrolling");
  });

  it("任意容器触发 scroll 时标记 data-scrolling，续滚重置计时并在停滚后清理", () => {
    vi.useFakeTimers();
    const detach = attachScrollbarActivity(document, 800);
    const box = document.createElement("div");
    document.body.appendChild(box);

    box.dispatchEvent(new Event("scroll"));
    expect(box.getAttribute("data-scrolling")).toBe("true");

    vi.advanceTimersByTime(500);
    expect(box.getAttribute("data-scrolling")).toBe("true");

    // 续滚重置 800ms 空闲计时。
    box.dispatchEvent(new Event("scroll"));
    vi.advanceTimersByTime(500);
    expect(box.getAttribute("data-scrolling")).toBe("true");

    vi.advanceTimersByTime(300);
    expect(box.hasAttribute("data-scrolling")).toBe(false);

    detach();
  });

  it("卸载监听时立即清理全部定时器与残留属性，后续滚动不再标记", () => {
    vi.useFakeTimers();
    const detach = attachScrollbarActivity(document, 800);
    const box = document.createElement("div");
    document.body.appendChild(box);

    box.dispatchEvent(new Event("scroll"));
    expect(box.getAttribute("data-scrolling")).toBe("true");

    detach();
    expect(box.hasAttribute("data-scrolling")).toBe(false);

    box.dispatchEvent(new Event("scroll"));
    expect(box.hasAttribute("data-scrolling")).toBe(false);
  });
});
