import type { Platform } from "@/types/ipc-common";

export type RightPaneToggleKeyEvent = Pick<
  KeyboardEvent,
  "key" | "ctrlKey" | "metaKey" | "altKey" | "shiftKey" | "isComposing"
>;

export type RightPaneShortcutEvent = RightPaneToggleKeyEvent &
  Partial<Pick<KeyboardEvent, "defaultPrevented" | "repeat">>;

/** 判定按键组合是否为工作面板开关快捷键（Ctrl+J / macOS Cmd+J），忽略修饰键错配与 IME 合成态。 */
export function isRightPaneToggleKey(
  event: RightPaneToggleKeyEvent,
  platform: Platform | null,
): boolean {
  if (event.isComposing || event.altKey || event.shiftKey) return false;
  if (event.key.toLowerCase() !== "j") return false;
  if (platform === "macos") return event.metaKey && !event.ctrlKey;
  if (platform === null) return event.ctrlKey !== event.metaKey;
  return event.ctrlKey && !event.metaKey;
}

/** 判定全局键盘事件是否应触发工作面板开关（在基础键位匹配之上额外排除已消费与长按连发事件）。 */
export function matchesRightPaneShortcut(
  event: RightPaneShortcutEvent,
  platform: Platform | null,
): boolean {
  if (event.defaultPrevented || event.repeat) return false;
  return isRightPaneToggleKey(event, platform);
}
