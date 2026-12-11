// 外观偏好管理（docs/design/tokens.md 第 1 节）：仅向 localStorage 写入外观偏好，严禁存密钥或连接参数。

export type ThemePreference = "system" | "light" | "dark";
export type EffectiveTheme = "light" | "dark";

export const THEME_STORAGE_KEY = "zach-agent:theme";

/** 与 src/styles.css 亮/暗 `--surface-canvas` 一致，由 design-tokens.test.ts 锁定同步。 */
export const LIGHT_SURFACE_CANVAS_HEX = "#FAFBFD";
export const DARK_SURFACE_CANVAS_HEX = "#161920";

const HEX_COLOR_RE = /^#[0-9a-f]{6}$/i;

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

export function resolveEffectiveTheme(preference: ThemePreference): EffectiveTheme {
  if (preference === "light" || preference === "dark") return preference;
  if (typeof window !== "undefined" && typeof window.matchMedia === "function") {
    return window.matchMedia("(prefers-color-scheme: dark)").matches ? "dark" : "light";
  }
  return "light";
}

/** 读取当前生效画布背景色（优先取 CSS `--surface-canvas`，无样式环境回退与 tokens 一致的亮/暗常量）。 */
export function resolveCanvasBackgroundColor(preference: ThemePreference): string {
  if (typeof window !== "undefined" && typeof window.getComputedStyle === "function") {
    const cssValue = window
      .getComputedStyle(document.documentElement)
      .getPropertyValue("--surface-canvas")
      .trim();
    if (HEX_COLOR_RE.test(cssValue)) {
      return cssValue.toUpperCase();
    }
  }
  return resolveEffectiveTheme(preference) === "dark"
    ? DARK_SURFACE_CANVAS_HEX
    : LIGHT_SURFACE_CANVAS_HEX;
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
