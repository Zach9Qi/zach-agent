import { getCurrentWindow } from "@tauri-apps/api/window";

// 窗口无系统标题栏，最小化/最大化/关闭由自绘标题栏调用；对应权限见 src-tauri/capabilities/default.json。
export function minimizeWindow(): Promise<void> {
  return getCurrentWindow().minimize();
}

export function toggleMaximizeWindow(): Promise<void> {
  return getCurrentWindow().toggleMaximize();
}

export function closeWindow(): Promise<void> {
  return getCurrentWindow().close();
}
