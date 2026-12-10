import { invoke } from "@tauri-apps/api/core";

import { isTauriDesktop } from "@/services/window";
import type { AppInfo } from "@/types/ipc-app-info";

export function fetchAppInfo(): Promise<AppInfo> {
  if (!isTauriDesktop()) {
    return Promise.reject(new Error("未检测到桌面端 Tauri 运行时"));
  }
  return invoke<AppInfo>("app_info");
}
