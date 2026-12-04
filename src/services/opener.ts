import { openUrl } from "@tauri-apps/plugin-opener";

import { isTauriDesktop } from "./window";

export const OPEN_URL_FAILED_MESSAGE = "无法打开链接";

export type OpenExternalUrlResult = { ok: true } | { ok: false; message: string };

// 外链只放行 http:// 与 https:// 绝对地址（spec T-031 Q3）：
// 拒绝 javascript:、file:、data:、tauri:、mailto:、相对路径、锚点与无双斜杠的 http:host；
// 并返回经 URL 规范化的 href（小写 scheme/host、无首尾空白），与 Rust tauri-plugin-opener 大小写敏感的 glob scope 对齐。
export function normalizeExternalHttpUrl(href: string | null | undefined): string | null {
  if (!href) return null;
  const trimmed = href.trim();
  if (!/^https?:\/\//i.test(trimmed)) return null;
  let parsed: URL;
  try {
    parsed = new URL(trimmed);
  } catch {
    return null;
  }
  if (parsed.protocol !== "https:" && parsed.protocol !== "http:") return null;
  return parsed.href;
}

export function isExternalHttpUrl(href: string | null | undefined): href is string {
  return normalizeExternalHttpUrl(href) !== null;
}

// 桌面端经 opener 插件交给系统浏览器（capability scope 仅 https://* 与 http://*），浏览器预览模式开新标签页。
// 失败（scope 不匹配、插件报错、window.open 抛错）一律收敛为结果值，调用方不需要也不应该 catch。
export async function openExternalUrl(url: string): Promise<OpenExternalUrlResult> {
  const normalized = normalizeExternalHttpUrl(url);
  if (!normalized) {
    return { ok: false, message: OPEN_URL_FAILED_MESSAGE };
  }
  try {
    if (isTauriDesktop()) {
      await openUrl(normalized);
    } else {
      // noopener 时 window.open 规范上返回 null，不能据此判断失败。
      window.open(normalized, "_blank", "noopener,noreferrer");
    }
    return { ok: true };
  } catch {
    return { ok: false, message: OPEN_URL_FAILED_MESSAGE };
  }
}
