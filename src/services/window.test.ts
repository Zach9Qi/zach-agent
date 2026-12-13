import { afterEach, describe, expect, it, vi } from "vitest";

const isTauriMock = vi.fn<() => boolean>(() => false);
const minimizeMock = vi.fn<() => Promise<void>>(async () => undefined);
const toggleMaximizeMock = vi.fn<() => Promise<void>>(async () => undefined);
const isMaximizedMock = vi.fn<() => Promise<boolean>>(async () => true);
const closeMock = vi.fn<() => Promise<void>>(async () => undefined);
const setBackgroundColorMock = vi.fn<() => Promise<void>>(async () => undefined);

vi.mock("@tauri-apps/api/core", () => ({
  isTauri: () => isTauriMock(),
}));

vi.mock("@tauri-apps/api/window", () => ({
  getCurrentWindow: () => ({
    minimize: minimizeMock,
    toggleMaximize: toggleMaximizeMock,
    isMaximized: isMaximizedMock,
    close: closeMock,
  }),
}));

vi.mock("@tauri-apps/api/webviewWindow", () => ({
  getCurrentWebviewWindow: () => ({
    setBackgroundColor: setBackgroundColorMock,
  }),
}));

import {
  closeWindow,
  isTauriDesktop,
  isWindowMaximized,
  minimizeWindow,
  setWindowBackgroundColor,
  toggleMaximizeWindow,
} from "./window";

interface WindowBridge {
  __TAURI_INTERNALS__?: unknown;
}

afterEach(() => {
  delete (window as WindowBridge).__TAURI_INTERNALS__;
  isTauriMock.mockReset();
  minimizeMock.mockClear();
  toggleMaximizeMock.mockClear();
  isMaximizedMock.mockClear();
  closeMock.mockClear();
  setBackgroundColorMock.mockClear();
});

describe("window 桌面宿主判定与预览安全降级", () => {
  it("isTauriDesktop 同时校验 isTauri() 与 window.__TAURI_INTERNALS__（四象限）", () => {
    isTauriMock.mockReturnValue(false);
    expect(isTauriDesktop()).toBe(false);

    (window as WindowBridge).__TAURI_INTERNALS__ = {};
    expect(isTauriDesktop()).toBe(false);

    isTauriMock.mockReturnValue(true);
    expect(isTauriDesktop()).toBe(true);

    delete (window as WindowBridge).__TAURI_INTERNALS__;
    expect(isTauriDesktop()).toBe(false);
  });

  it("浏览器预览态（含仅 isTauri 为真但缺 __TAURI_INTERNALS__）下窗口控制函数安全返回不抛错且零调用", async () => {
    isTauriMock.mockReturnValue(true);
    await expect(minimizeWindow()).resolves.toBeUndefined();
    await expect(toggleMaximizeWindow()).resolves.toBeUndefined();
    await expect(isWindowMaximized()).resolves.toBe(false);
    await expect(closeWindow()).resolves.toBeUndefined();
    await expect(setWindowBackgroundColor("#000000")).resolves.toBeUndefined();

    expect(minimizeMock).not.toHaveBeenCalled();
    expect(toggleMaximizeMock).not.toHaveBeenCalled();
    expect(isMaximizedMock).not.toHaveBeenCalled();
    expect(closeMock).not.toHaveBeenCalled();
    expect(setBackgroundColorMock).not.toHaveBeenCalled();
  });
});
