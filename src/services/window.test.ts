import { afterEach, describe, expect, it, vi } from "vitest";

import {
  closeWindow,
  isTauriDesktop,
  isWindowMaximized,
  minimizeWindow,
  setWindowBackgroundColor,
  toggleMaximizeWindow,
} from "./window";

interface TauriTestWindow extends Window {
  isTauri?: boolean;
  __TAURI_INTERNALS__?: {
    invoke: (cmd: string, args?: unknown) => Promise<unknown>;
    metadata: {
      currentWindow: { label: string };
      currentWebview: { label: string; windowLabel: string };
    };
  };
}

function resetTauriGlobals() {
  const win = window as TauriTestWindow;
  delete win.isTauri;
  delete win.__TAURI_INTERNALS__;
}

afterEach(() => {
  resetTauriGlobals();
});

describe("window 服务与桌面运行时判定", () => {
  it("仅当 isTauri() 与 window.__TAURI_INTERNALS__ 同时为真时返回 true", () => {
    const win = window as TauriTestWindow;
    expect(isTauriDesktop()).toBe(false);

    win.isTauri = true;
    expect(isTauriDesktop()).toBe(false);

    delete win.isTauri;
    win.__TAURI_INTERNALS__ = {
      invoke: vi.fn(),
      metadata: {
        currentWindow: { label: "main" },
        currentWebview: { label: "main", windowLabel: "main" },
      },
    };
    expect(isTauriDesktop()).toBe(false);

    win.isTauri = true;
    expect(isTauriDesktop()).toBe(true);
  });

  it("非 Tauri 运行时调用窗口动作安全返回而不抛出异常", async () => {
    await expect(minimizeWindow()).resolves.toBeUndefined();
    await expect(toggleMaximizeWindow()).resolves.toBeUndefined();
    await expect(isWindowMaximized()).resolves.toBe(false);
    await expect(closeWindow()).resolves.toBeUndefined();
    await expect(setWindowBackgroundColor("#161920")).resolves.toBeUndefined();
  });

  it("Tauri 运行时通过 IPC 派发窗口最小化、最大化、状态查询、关闭与画布底色同步命令", async () => {
    const invoke = vi.fn().mockImplementation((cmd: string) => {
      if (cmd === "plugin:window|is_maximized") return Promise.resolve(true);
      return Promise.resolve(undefined);
    });
    const win = window as TauriTestWindow;
    win.isTauri = true;
    win.__TAURI_INTERNALS__ = {
      invoke,
      metadata: {
        currentWindow: { label: "main" },
        currentWebview: { label: "main", windowLabel: "main" },
      },
    };

    await minimizeWindow();
    await toggleMaximizeWindow();
    await expect(isWindowMaximized()).resolves.toBe(true);
    await closeWindow();
    await setWindowBackgroundColor("#161920");

    expect(invoke.mock.calls.map(([cmd]) => cmd)).toEqual([
      "plugin:window|minimize",
      "plugin:window|toggle_maximize",
      "plugin:window|is_maximized",
      "plugin:window|close",
      "plugin:window|set_background_color",
      "plugin:webview|set_webview_background_color",
    ]);
    expect(invoke.mock.calls[4]?.[1]).toEqual({ label: "main", value: "#161920" });
    expect(invoke.mock.calls[5]?.[1]).toEqual({ label: "main", value: "#161920" });
  });
});
