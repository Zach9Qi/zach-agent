// 外观偏好管理（docs/design/tokens.md 第 1 节）：仅向 localStorage 写入外观偏好，严禁存密钥或连接参数。

export type ThemePreference = "system" | "light" | "dark";

export const THEME_STORAGE_KEY = "zach-agent:theme";

export function isThemePreference(value: unknown): value is ThemePreference {
  return value === "system" || value === "light" || value === "dark";
}

export function readThemePreference(): ThemePreference {
  try {
    const raw = window.localStorage.getItem(THEME_STORAGE_KEY);
    return isThemePreference(raw) ? raw : "system";
  } catch {
    return "system";
  }
}

export function applyThemePreference(preference: ThemePreference): void {
  const root = document.documentElement;
  if (preference === "system") {
    delete root.dataset.theme;
  } else {
    root.dataset.theme = preference;
  }
}

export function saveThemePreference(preference: ThemePreference): void {
  applyThemePreference(preference);
  try {
    window.localStorage.setItem(THEME_STORAGE_KEY, preference);
  } catch {
    // 浏览器隐私模式或禁用存储时仅保留当前会话的 DOM 主题态，不阻断交互。
  }
}
