import { fireEvent, render, screen } from "@testing-library/react";
import { useRef, useState } from "react";
import { createPortal } from "react-dom";
import { describe, expect, it, vi } from "vitest";

import { useDismissibleLayer, type DismissReason } from "./use-dismissible-layer";

function PortalLayerHarness({
  initialOpen = true,
  captureEscape = true,
  onDismiss,
}: {
  initialOpen?: boolean;
  captureEscape?: boolean;
  onDismiss: (reason: DismissReason) => void;
}) {
  const [open, setOpen] = useState(initialOpen);
  const [tick, setTick] = useState(0);
  const triggerRef = useRef<HTMLButtonElement>(null);
  const popupRef = useRef<HTMLDivElement>(null);

  useDismissibleLayer({
    open,
    refs: [triggerRef, popupRef],
    captureEscape,
    onDismiss: (reason) => {
      onDismiss(reason);
      setOpen(false);
    },
  });

  return (
    <div>
      <button ref={triggerRef} type="button" onClick={() => setOpen((v) => !v)}>
        触发器
      </button>
      <button type="button" onClick={() => setTick((v) => v + 1)}>
        重渲染 {tick}
      </button>
      <button type="button">外部区域</button>
      {open &&
        createPortal(
          <div ref={popupRef} role="dialog" aria-label="浮层内容">
            <button type="button">浮层内按钮</button>
          </div>,
          document.body,
        )}
    </div>
  );
}

describe("useDismissibleLayer 共享轻浮层关闭 Hook", () => {
  it("点击触发器与 Portal 浮层内部均不关闭，点击外部区域触发 outside", () => {
    const onDismiss = vi.fn();
    render(<PortalLayerHarness onDismiss={onDismiss} />);

    expect(screen.getByRole("dialog", { name: "浮层内容" })).toBeInTheDocument();

    fireEvent.pointerDown(screen.getByRole("button", { name: "触发器" }));
    fireEvent.pointerDown(screen.getByRole("button", { name: "浮层内按钮" }));
    expect(onDismiss).not.toHaveBeenCalled();
    expect(screen.getByRole("dialog", { name: "浮层内容" })).toBeInTheDocument();

    fireEvent.pointerDown(screen.getByRole("button", { name: "外部区域" }));
    expect(onDismiss).toHaveBeenCalledTimes(1);
    expect(onDismiss).toHaveBeenCalledWith("outside");
    expect(screen.queryByRole("dialog", { name: "浮层内容" })).not.toBeInTheDocument();
  });

  it("默认捕获阶段消费 Escape 并阻止冒泡，IME 组词或已被消费的 Escape 不误关", () => {
    const onDismiss = vi.fn();
    const bubbleKeyDown = vi.fn();
    window.addEventListener("keydown", bubbleKeyDown);
    try {
      render(<PortalLayerHarness onDismiss={onDismiss} />);

      // 输入法组词中的 Escape 忽略且不阻断事件冒泡，交由输入法正常取消候选词。
      fireEvent.keyDown(document.body, { key: "Escape", isComposing: true });
      expect(onDismiss).not.toHaveBeenCalled();
      expect(bubbleKeyDown).toHaveBeenCalledTimes(1);

      bubbleKeyDown.mockClear();

      // 普通 Escape 在捕获阶段被消费并阻断冒泡（真实键盘事件目标为焦点元素或 document.body）。
      fireEvent.keyDown(document.body, { key: "Escape" });
      expect(onDismiss).toHaveBeenCalledTimes(1);
      expect(onDismiss).toHaveBeenCalledWith("escape");
      expect(bubbleKeyDown).not.toHaveBeenCalled();
      expect(screen.queryByRole("dialog", { name: "浮层内容" })).not.toBeInTheDocument();
    } finally {
      window.removeEventListener("keydown", bubbleKeyDown);
    }
  });

  it("captureEscape=false 时，若内层已 preventDefault 则不重复触发关闭", () => {
    const onDismiss = vi.fn();
    const innerCapture = (event: KeyboardEvent) => {
      if (event.key === "Escape") {
        event.preventDefault();
      }
    };
    window.addEventListener("keydown", innerCapture, true);
    try {
      render(<PortalLayerHarness captureEscape={false} onDismiss={onDismiss} />);
      fireEvent.keyDown(document.body, { key: "Escape" });
      expect(onDismiss).not.toHaveBeenCalled();
      expect(screen.getByRole("dialog", { name: "浮层内容" })).toBeInTheDocument();
    } finally {
      window.removeEventListener("keydown", innerCapture, true);
    }
  });

  it("所有 ref 均未挂载时不误关；关闭态与重渲染期间不重复绑定 window 监听", () => {
    const addSpy = vi.spyOn(window, "addEventListener");
    const removeSpy = vi.spyOn(window, "removeEventListener");
    try {
      function UnmountedRefProbe({ open, onDismiss }: { open: boolean; onDismiss: () => void }) {
        const emptyRef = useRef<HTMLDivElement>(null);
        useDismissibleLayer({ open, refs: [emptyRef], onDismiss });
        return <button type="button">外部点</button>;
      }

      const onEmptyDismiss = vi.fn();
      const { unmount } = render(<UnmountedRefProbe open onDismiss={onEmptyDismiss} />);
      fireEvent.pointerDown(screen.getByRole("button", { name: "外部点" }));
      expect(onEmptyDismiss).not.toHaveBeenCalled();
      unmount();

      addSpy.mockClear();
      removeSpy.mockClear();

      const onDismiss = vi.fn();
      const view = render(<PortalLayerHarness initialOpen={false} onDismiss={onDismiss} />);
      // 初始关闭态不注册 pointerdown / keydown 监听。
      const addedWhenClosed = addSpy.mock.calls.filter(
        ([type]) => type === "pointerdown" || type === "keydown",
      );
      expect(addedWhenClosed).toHaveLength(0);

      fireEvent.click(screen.getByRole("button", { name: "触发器" }));
      const addedAfterOpen = addSpy.mock.calls.filter(
        ([type]) => type === "pointerdown" || type === "keydown",
      );
      expect(addedAfterOpen).toHaveLength(2);

      // 浮层开启期间父组件重渲染（内联 refs 数组与回调变化）不应反复解绑/重绑全局监听。
      fireEvent.click(screen.getByRole("button", { name: /重渲染/ }));
      fireEvent.click(screen.getByRole("button", { name: /重渲染/ }));
      const addedAfterRerender = addSpy.mock.calls.filter(
        ([type]) => type === "pointerdown" || type === "keydown",
      );
      expect(addedAfterRerender).toHaveLength(2);

      view.unmount();
      const removedOnUnmount = removeSpy.mock.calls.filter(
        ([type]) => type === "pointerdown" || type === "keydown",
      );
      expect(removedOnUnmount).toHaveLength(2);
    } finally {
      addSpy.mockRestore();
      removeSpy.mockRestore();
    }
  });

  it("重渲染更新回调闭包与 refs 容器列表后，不重绑监听且同步执行最新回调与新 ref 判定", () => {
    const seen: Array<{ reason: DismissReason; version: number }> = [];

    function UpdatingLayerHarness() {
      const [open, setOpen] = useState(true);
      const [version, setVersion] = useState(1);
      const primaryRef = useRef<HTMLDivElement>(null);
      const extraRef = useRef<HTMLDivElement>(null);

      // version >= 2 时切换为包含 extraRef 的新 refs 列表，且回调闭包捕获最新 version。
      useDismissibleLayer({
        open,
        refs: version >= 2 ? [primaryRef, extraRef] : [primaryRef],
        onDismiss: (reason) => {
          seen.push({ reason, version });
          setOpen(false);
        },
      });

      return (
        <div>
          <div ref={primaryRef}>
            <button type="button" onClick={() => setVersion((v) => v + 1)}>
              升级版本
            </button>
          </div>
          <div ref={extraRef}>
            <button type="button">扩展内部区域</button>
          </div>
          <button type="button">外部区域</button>
          <button type="button" onClick={() => setOpen(true)}>
            重新打开
          </button>
          {open && <div role="dialog" aria-label="动态浮层" />}
        </div>
      );
    }

    render(<UpdatingLayerHarness />);

    // 升级至 version=2：不重绑监听，但 useLayoutEffect 须同步最新 refs（包含 extraRef）与最新回调闭包。
    fireEvent.click(screen.getByRole("button", { name: "升级版本" }));

    // 若 refs 未同步，点击扩展内部区域会被误判为外部点击并关闭浮层。
    fireEvent.pointerDown(screen.getByRole("button", { name: "扩展内部区域" }));
    expect(seen).toEqual([]);
    expect(screen.getByRole("dialog", { name: "动态浮层" })).toBeInTheDocument();

    // 点击外部区域时须调用 version=2 的最新闭包，而非挂载时的 version=1。
    fireEvent.pointerDown(screen.getByRole("button", { name: "外部区域" }));
    expect(seen).toEqual([{ reason: "outside", version: 2 }]);
    expect(screen.queryByRole("dialog", { name: "动态浮层" })).not.toBeInTheDocument();

    // 重新打开后再次升级到 version=3，按 Escape 同样拿到最新闭包。
    fireEvent.click(screen.getByRole("button", { name: "重新打开" }));
    fireEvent.click(screen.getByRole("button", { name: "升级版本" }));
    fireEvent.keyDown(document.body, { key: "Escape" });
    expect(seen).toEqual([
      { reason: "outside", version: 2 },
      { reason: "escape", version: 3 },
    ]);
  });

  it("所在祖先处于 hidden 或 inert 时不拦截前台 Escape 或外部 pointerdown", () => {
    const onDismiss = vi.fn();
    const bubbleKeyDown = vi.fn();

    function HiddenLayerHarness({ hidden, inert }: { hidden?: boolean; inert?: boolean }) {
      const containerRef = useRef<HTMLDivElement>(null);
      useDismissibleLayer({ open: true, refs: [containerRef], onDismiss });
      return (
        <div>
          <div hidden={hidden} inert={inert || undefined}>
            <div ref={containerRef}>
              <div role="dialog" aria-label="后台保活浮层" />
            </div>
          </div>
          <button type="button">前台按钮</button>
        </div>
      );
    }

    window.addEventListener("keydown", bubbleKeyDown);
    try {
      const { rerender } = render(<HiddenLayerHarness hidden inert />);
      fireEvent.keyDown(document.body, { key: "Escape" });
      fireEvent.pointerDown(screen.getByRole("button", { name: "前台按钮" }));
      expect(onDismiss).not.toHaveBeenCalled();
      expect(bubbleKeyDown).toHaveBeenCalledTimes(1);

      // 恢复可见后立即恢复正常拦截。
      bubbleKeyDown.mockClear();
      rerender(<HiddenLayerHarness hidden={false} inert={false} />);
      fireEvent.keyDown(document.body, { key: "Escape" });
      expect(onDismiss).toHaveBeenCalledWith("escape");
      expect(bubbleKeyDown).not.toHaveBeenCalled();
    } finally {
      window.removeEventListener("keydown", bubbleKeyDown);
    }
  });
});
