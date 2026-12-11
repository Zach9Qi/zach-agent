import { fireEvent, render, screen, waitFor } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { describe, expect, it, vi } from "vitest";

import type { TerminalSessionDto } from "@/types/ipc-terminal";

import { TerminalHeader } from "./TerminalHeader";
import { TerminalPane } from "./TerminalPane";

function makeSession(overrides: Partial<TerminalSessionDto> = {}): TerminalSessionDto {
  return {
    terminalId: "term-1",
    role: "user",
    shellKind: "zsh",
    cwd: "/Users/demo/zach-agent",
    cwdTrust: "verified",
    cols: 80,
    rows: 24,
    commandState: { kind: "idle" },
    alternateScreen: false,
    awaitingInput: false,
    ...overrides,
  };
}

describe("TerminalHeader 与 TerminalPane 交互契约", () => {
  it("浏览器预览态展示克制空态、禁用新建与清屏且零调用终端回调", () => {
    const onAttach = vi.fn();
    const onCreate = vi.fn();
    render(
      <>
        <TerminalHeader
          isDesktop={false}
          terminals={[]}
          activeTerminalId={null}
          creating={false}
          onSelect={vi.fn()}
          onCreate={onCreate}
          onClear={vi.fn()}
          onClose={vi.fn()}
        />
        <TerminalPane
          isDesktop={false}
          platform="windows"
          active
          viewportRect={{ width: 460, height: 600 }}
          state={{
            allTerminals: [],
            visibleTerminalIds: new Set(),
            activeTerminalId: null,
            clearSignals: {},
            creating: false,
            error: null,
          }}
          actions={{
            onCreate,
            onDismissError: vi.fn(),
            onRefresh: vi.fn(),
            onAttach,
            onWriteInput: vi.fn(),
            onResize: vi.fn(),
            onViewportError: vi.fn(),
          }}
        />
      </>,
    );

    expect(screen.getByText("内置终端仅在桌面应用中可用")).toBeVisible();
    expect(screen.getByRole("button", { name: "新建终端" })).toBeDisabled();
    expect(screen.getByRole("button", { name: "清空终端屏幕" })).toBeDisabled();
    expect(onAttach).not.toHaveBeenCalled();
    expect(onCreate).not.toHaveBeenCalled();
  });

  it("多标签头去冗余展示命令/目录与仅 Agent 徽标，支持键盘切换、关闭、清屏与新建", async () => {
    const user = userEvent.setup();
    const onSelect = vi.fn();
    const onClose = vi.fn();
    const onClear = vi.fn();
    const onCreate = vi.fn();
    const sessions = [
      makeSession({
        terminalId: "t-agent",
        role: "agent",
        cwd: "/repo/api",
        commandState: { kind: "running", commandId: "cmd-1", startedAtMs: 1 },
      }),
      makeSession({
        terminalId: "t-user",
        role: "user",
        cwd: "/repo/web",
        awaitingInput: true,
      }),
      makeSession({
        terminalId: "t-done",
        role: "user",
        cwd: "/repo/cli",
        commandState: { kind: "exited", exitCode: 0 },
      }),
    ];

    render(
      <TerminalHeader
        isDesktop
        terminals={sessions}
        activeTerminalId="t-agent"
        workspaceRoot="/repo/api"
        commandLabels={new Map([["t-agent", "cargo test"]])}
        creating={false}
        onSelect={onSelect}
        onCreate={onCreate}
        onClear={onClear}
        onClose={onClose}
      />,
    );

    const tabs = screen.getAllByRole("tab");
    expect(tabs).toHaveLength(3);
    expect(tabs[0]).toHaveAttribute("aria-selected", "true");
    expect(tabs[0]).toHaveTextContent("cargo test");
    expect(tabs[0]).toHaveTextContent("Agent");
    expect(tabs[1]).not.toHaveTextContent("用户");
    expect(screen.getByLabelText("运行中")).toBeVisible();
    expect(screen.getByLabelText("等待输入")).toBeVisible();
    expect(screen.getByLabelText("已退出（0）")).toBeVisible();

    tabs[0]?.focus();
    await user.keyboard("{ArrowRight}");
    expect(onSelect).toHaveBeenCalledWith("t-user");

    await user.click(screen.getByRole("button", { name: "关闭终端 web" }));
    expect(onClose).toHaveBeenCalledWith("t-user");

    await user.click(screen.getByRole("button", { name: "清空终端屏幕" }));
    expect(onClear).toHaveBeenCalledOnce();

    await user.click(screen.getByRole("button", { name: "新建终端" }));
    expect(onCreate).toHaveBeenCalledOnce();
  });

  it("焦点在终端视口内时 Escape 止步不冒泡到 window，但 Ctrl+J 正常冒泡切换右栏", () => {
    const session = makeSession({ terminalId: "t-focus" });
    const onAttach = vi.fn().mockResolvedValue({
      terminalId: "t-focus",
      seq: 1,
      cols: 80,
      rows: 24,
      replayAnsi: "ready",
    });

    const windowEvents: string[] = [];
    const onWindowKeyDown = (event: KeyboardEvent) => {
      windowEvents.push(`${event.ctrlKey ? "Ctrl+" : ""}${event.key}`);
    };
    window.addEventListener("keydown", onWindowKeyDown);

    try {
      const { container } = render(
        <TerminalPane
          isDesktop
          platform="windows"
          active
          viewportRect={{ width: 460, height: 600 }}
          state={{
            allTerminals: [session],
            visibleTerminalIds: new Set(["t-focus"]),
            activeTerminalId: "t-focus",
            clearSignals: {},
            creating: false,
            error: null,
          }}
          actions={{
            onCreate: vi.fn(),
            onDismissError: vi.fn(),
            onRefresh: vi.fn(),
            onAttach,
            onWriteInput: vi.fn().mockResolvedValue(undefined),
            onResize: vi.fn().mockResolvedValue(undefined),
            onViewportError: vi.fn(),
          }}
        />,
      );

      const host = container.querySelector(".terminal-xterm-host");
      expect(host).not.toBeNull();
      expect(container.querySelector("[data-terminal-footer]")).toHaveTextContent("80×24");
      if (!host) return;

      fireEvent.keyDown(host, { key: "Escape", bubbles: true });
      fireEvent.keyDown(host, { key: "c", ctrlKey: true, bubbles: true });
      fireEvent.keyDown(host, { key: "ArrowUp", bubbles: true });
      expect(windowEvents).toEqual([]);

      fireEvent.keyDown(host, { key: "j", ctrlKey: true, bubbles: true });
      expect(windowEvents).toEqual(["Ctrl+j"]);
    } finally {
      window.removeEventListener("keydown", onWindowKeyDown);
    }
  });

  it("大段粘贴紧随回车时按串行写队列严格 FIFO 发送，且 IpcError 纯对象拒绝上报清晰文本", async () => {
    const origMatchMedia = window.matchMedia;
    const origGetContext = HTMLCanvasElement.prototype.getContext;
    window.matchMedia = vi.fn().mockReturnValue({
      matches: false,
      media: "",
      onchange: null,
      addEventListener: vi.fn(),
      removeEventListener: vi.fn(),
      addListener: vi.fn(),
      removeListener: vi.fn(),
      dispatchEvent: vi.fn(),
    });
    HTMLCanvasElement.prototype.getContext = vi.fn().mockReturnValue({
      fillRect: vi.fn(),
      clearRect: vi.fn(),
      getImageData: () => ({ data: new Uint8ClampedArray(4) }),
      putImageData: vi.fn(),
      createImageData: () => [],
      setTransform: vi.fn(),
      drawImage: vi.fn(),
      save: vi.fn(),
      fillText: vi.fn(),
      restore: vi.fn(),
      beginPath: vi.fn(),
      moveTo: vi.fn(),
      lineTo: vi.fn(),
      closePath: vi.fn(),
      stroke: vi.fn(),
      translate: vi.fn(),
      scale: vi.fn(),
      rotate: vi.fn(),
      arc: vi.fn(),
      fill: vi.fn(),
      measureText: () => ({ width: 8 }),
      transform: vi.fn(),
      rect: vi.fn(),
      clip: vi.fn(),
    }) as unknown as typeof HTMLCanvasElement.prototype.getContext;

    const session = makeSession({ terminalId: "t-serial" });
    const startedChunks: string[] = [];
    const resolvers: Array<() => void> = [];
    let shouldRejectNext = false;

    const onWriteInput = vi.fn((_terminalId: string, data: string) => {
      startedChunks.push(data);
      if (shouldRejectNext) {
        shouldRejectNext = false;
        return Promise.reject({
          code: "INVALID_INPUT",
          message: "终端进程已关闭",
          retryable: false,
        });
      }
      return new Promise<void>((resolve) => {
        resolvers.push(resolve);
      });
    });
    const onViewportError = vi.fn();

    try {
      const { container } = render(
        <TerminalPane
          isDesktop
          platform="windows"
          active
          viewportRect={{ width: 460, height: 600 }}
          state={{
            allTerminals: [session],
            visibleTerminalIds: new Set(["t-serial"]),
            activeTerminalId: "t-serial",
            clearSignals: {},
            creating: false,
            error: null,
          }}
          actions={{
            onCreate: vi.fn(),
            onDismissError: vi.fn(),
            onRefresh: vi.fn(),
            onAttach: vi.fn().mockResolvedValue({
              terminalId: "t-serial",
              seq: 1,
              cols: 80,
              rows: 24,
              replayAnsi: "",
            }),
            onWriteInput,
            onResize: vi.fn().mockResolvedValue(undefined),
            onViewportError,
          }}
        />,
      );

      const textarea = container.querySelector("textarea.xterm-helper-textarea");
      expect(textarea).not.toBeNull();
      if (!textarea) return;

      // 连续触发 20 KiB 粘贴（会切为 2 片）与紧随其后的粘贴事件：片 1 未完成前绝不并发发出片 2 或后续输入。
      const largePaste = "a".repeat(20 * 1024);
      fireEvent.paste(textarea, {
        clipboardData: { getData: () => largePaste },
      });
      fireEvent.paste(textarea, {
        clipboardData: { getData: () => "TAIL" },
      });

      await waitFor(() => {
        expect(startedChunks).toHaveLength(1);
      });
      expect(startedChunks[0]).toHaveLength(16 * 1024);
      expect(onWriteInput).toHaveBeenCalledTimes(1);

      resolvers.shift()?.();
      await waitFor(() => {
        expect(startedChunks).toHaveLength(2);
      });
      expect(startedChunks[1]).toHaveLength(4 * 1024);

      resolvers.shift()?.();
      await waitFor(() => {
        expect(startedChunks).toHaveLength(3);
      });
      expect(startedChunks[2]).toBe("TAIL");
      resolvers.shift()?.();

      // 后端抛出纯对象 IpcError 时必须格式化出 message，不能输出 "[object Object]"。
      shouldRejectNext = true;
      fireEvent.paste(textarea, {
        clipboardData: { getData: () => "x" },
      });
      await waitFor(() => {
        expect(onViewportError).toHaveBeenCalledWith("终端进程已关闭");
      });
    } finally {
      window.matchMedia = origMatchMedia;
      HTMLCanvasElement.prototype.getContext = origGetContext;
    }
  });
});
