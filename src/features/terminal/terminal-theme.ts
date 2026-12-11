import type { ITheme } from "@xterm/xterm";

// 与 ADR-0026 第 5 节对齐的 macOS / Oh My Zsh 等宽排版标尺。
export const TERMINAL_FONT_FAMILY =
  '"SF Mono", "JetBrains Mono", "Cascadia Mono", ui-monospace, Menlo, Consolas, monospace';
export const TERMINAL_FONT_SIZE = 13;
export const TERMINAL_LINE_HEIGHT = 1.5;

// 显式列出全部 20 个终端语义 CSS 变量字面量（兼作 src/test/frontend-hygiene.test.ts 静态引用锚点，禁止模板拼接）。
const TERMINAL_CSS_VARS = {
  background: "--terminal-bg",
  foreground: "--terminal-fg",
  cursor: "--terminal-cursor",
  selectionBackground: "--terminal-selection",
  black: "--terminal-ansi-0",
  red: "--terminal-ansi-1",
  green: "--terminal-ansi-2",
  yellow: "--terminal-ansi-3",
  blue: "--terminal-ansi-4",
  magenta: "--terminal-ansi-5",
  cyan: "--terminal-ansi-6",
  white: "--terminal-ansi-7",
  brightBlack: "--terminal-ansi-8",
  brightRed: "--terminal-ansi-9",
  brightGreen: "--terminal-ansi-10",
  brightYellow: "--terminal-ansi-11",
  brightBlue: "--terminal-ansi-12",
  brightMagenta: "--terminal-ansi-13",
  brightCyan: "--terminal-ansi-14",
  brightWhite: "--terminal-ansi-15",
  scrollbarSliderBackground: "--scrollbar-thumb",
  scrollbarSliderHoverBackground: "--scrollbar-thumb-hover",
  scrollbarSliderActiveBackground: "--scrollbar-thumb-hover",
} as const;

type ThemeKey = keyof typeof TERMINAL_CSS_VARS;

const CSS4_RGB_RE =
  /^rgba?\(\s*([\d.]+)\s+([\d.]+)\s+([\d.]+)\s*(?:\/\s*([\d.]+)(%?))?\s*\)$/i;

/**
 * 将 CSS Color 4 空格语法 rgb(r g b / a) 归一化为 xterm.js ThemeService 可解析的逗号分隔 rgba(r, g, b, a)。
 */
export function normalizeXtermColor(raw: string): string {
  const trimmed = raw.trim();
  const match = CSS4_RGB_RE.exec(trimmed);
  if (!match) return trimmed;
  const [, r, g, b, alphaRaw, percent] = match;
  if (alphaRaw === undefined) {
    return `rgb(${r}, ${g}, ${b})`;
  }
  const parsed = Number(alphaRaw);
  const alpha = Math.max(0, Math.min(1, percent ? parsed / 100 : parsed));
  return `rgba(${r}, ${g}, ${b}, ${alpha})`;
}

function readVar(style: CSSStyleDeclaration, name: string): string | undefined {
  const value = style.getPropertyValue(name).trim();
  return value.length > 0 ? normalizeXtermColor(value) : undefined;
}

/** 从当前文档根元素计算样式读取终端亮/暗语义 Token，构造 xterm.js ITheme。 */
export function readTerminalThemeFromCss(
  root: HTMLElement | null = typeof document !== "undefined" ? document.documentElement : null,
): ITheme {
  if (!root || typeof window === "undefined" || typeof window.getComputedStyle !== "function") {
    return {};
  }
  const style = window.getComputedStyle(root);
  const theme: ITheme = {};
  for (const key of Object.keys(TERMINAL_CSS_VARS) as ThemeKey[]) {
    const val = readVar(style, TERMINAL_CSS_VARS[key]);
    if (val !== undefined) {
      theme[key] = val;
    }
  }
  if (theme.background !== undefined) {
    theme.cursorAccent = theme.background;
  }
  return theme;
}

/**
 * 订阅应用主题切换（html[data-theme] 属性变化）与系统 prefers-color-scheme 变化，
 * 任一变更发生时立即重新求值并回调最新 xterm ITheme。
 */
export function subscribeTerminalThemeChanges(onChange: (theme: ITheme) => void): () => void {
  if (typeof document === "undefined" || typeof window === "undefined") {
    return () => undefined;
  }

  const root = document.documentElement;
  const emit = () => {
    onChange(readTerminalThemeFromCss(root));
  };

  const observer =
    typeof MutationObserver !== "undefined"
      ? new MutationObserver(() => {
          emit();
        })
      : null;
  observer?.observe(root, { attributes: true, attributeFilter: ["data-theme"] });

  const mediaQuery =
    typeof window.matchMedia === "function"
      ? window.matchMedia("(prefers-color-scheme: dark)")
      : null;
  const handleMediaChange = () => {
    emit();
  };
  mediaQuery?.addEventListener?.("change", handleMediaChange);

  return () => {
    observer?.disconnect();
    mediaQuery?.removeEventListener?.("change", handleMediaChange);
  };
}
