import { isTauri } from "@tauri-apps/api/core";
import { getCurrentWebviewWindow } from "@tauri-apps/api/webviewWindow";
import { getCurrentWindow } from "@tauri-apps/api/window";

interface WindowWithTauriInternals extends Window {
  __TAURI_INTERNALS__?: unknown;
}

// 统一按 ADR-0010 第 5 节同时校验 isTauri() 与 window.__TAURI_INTERNALS__，避免浏览器预览误触发桌面 IPC。
export function isTauriDesktop(): boolean {
  if (typeof window === "undefined") return false;
  const win = window as WindowWithTauriInternals;
  return isTauri() && Boolean(win.__TAURI_INTERNALS__);
}

// 窗口无系统标题栏，最小化/最大化/还原/关闭由自绘顶栏调用；对应权限见 src-tauri/capabilities/default.json。
export function minimizeWindow(): Promise<void> {
  if (!isTauriDesktop()) return Promise.resolve();
  return getCurrentWindow().minimize();
}

export function toggleMaximizeWindow(): Promise<void> {
  if (!isTauriDesktop()) return Promise.resolve();
  return getCurrentWindow().toggleMaximize();
}

export function isWindowMaximized(): Promise<boolean> {
  if (!isTauriDesktop()) return Promise.resolve(false);
  return getCurrentWindow().isMaximized().then(Boolean);
}

export function closeWindow(): Promise<void> {
  if (!isTauriDesktop()) return Promise.resolve();
  return getCurrentWindow().close();
}

// 同步原生窗口与 WebView 画布底色（对应 core:window:allow-set-background-color 与
// core:webview:allow-set-webview-background-color），消除快速拖拽缩放窗口时透出的纯黑底板。
export function setWindowBackgroundColor(color: string): Promise<void> {
  if (!isTauriDesktop()) return Promise.resolve();
  return getCurrentWebviewWindow().setBackgroundColor(color);
}
