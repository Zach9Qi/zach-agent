import { openUrl } from "@tauri-apps/plugin-opener";

import { isTauriDesktop } from "./window";

export const OPEN_URL_FAILED_MESSAGE = "无法打开链接";

export type OpenExternalUrlResult = { ok: true } | { ok: false; message: string };

// 外链只放行 http/https（spec T-031 Q3）：javascript:、file:、data:、tauri:、mailto:、相对路径与锚点都不打开。
export function isExternalHttpUrl(href: string | null | undefined): href is string {
  if (!href) return false;
  let parsed: URL;
  try {
    parsed = new URL(href);
  } catch {
    return false;
  }
  return parsed.protocol === "https:" || parsed.protocol === "http:";
}

// 桌面端经 opener 插件交给系统浏览器（capability scope 仅 https://* 与 http://*），浏览器预览模式开新标签页。
// 失败（scope 不匹配、插件报错、window.open 抛错）一律收敛为结果值，调用方不需要也不应该 catch。
export async function openExternalUrl(url: string): Promise<OpenExternalUrlResult> {
  if (!isExternalHttpUrl(url)) {
    return { ok: false, message: OPEN_URL_FAILED_MESSAGE };
  }
  try {
    if (isTauriDesktop()) {
      await openUrl(url);
    } else {
      // noopener 时 window.open 规范上返回 null，不能据此判断失败。
      window.open(url, "_blank", "noopener,noreferrer");
    }
    return { ok: true };
  } catch {
    return { ok: false, message: OPEN_URL_FAILED_MESSAGE };
  }
}
