import { afterEach, describe, expect, it, vi } from "vitest";

import { closeWindow, isTauriDesktop, minimizeWindow, toggleMaximizeWindow } from "./window";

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
    await expect(closeWindow()).resolves.toBeUndefined();
  });

  it("Tauri 运行时通过 IPC 派发窗口最小化、最大化与关闭命令", async () => {
    const invoke = vi.fn().mockResolvedValue(undefined);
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
    await closeWindow();

    expect(invoke.mock.calls.map(([cmd]) => cmd)).toEqual([
      "plugin:window|minimize",
      "plugin:window|toggle_maximize",
      "plugin:window|close",
    ]);
  });
});
