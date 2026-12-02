import { afterEach, beforeEach, describe, expect, it } from "vitest";

import {
  applyThemePreference,
  readThemePreference,
  saveThemePreference,
  THEME_STORAGE_KEY,
} from "./theme";

beforeEach(() => {
  window.localStorage.clear();
  delete document.documentElement.dataset.theme;
});

afterEach(() => {
  window.localStorage.clear();
  delete document.documentElement.dataset.theme;
});

describe("theme 主题偏好管理", () => {
  it("无持久化记录或值非法时回退为 system", () => {
    expect(readThemePreference()).toBe("system");

    window.localStorage.setItem(THEME_STORAGE_KEY, "neon");
    expect(readThemePreference()).toBe("system");
  });

  it("保存 light 与 dark 时同步更新 html[data-theme] 与 localStorage", () => {
    saveThemePreference("dark");
    expect(document.documentElement.dataset.theme).toBe("dark");
    expect(window.localStorage.getItem(THEME_STORAGE_KEY)).toBe("dark");
    expect(readThemePreference()).toBe("dark");

    saveThemePreference("light");
    expect(document.documentElement.dataset.theme).toBe("light");
    expect(window.localStorage.getItem(THEME_STORAGE_KEY)).toBe("light");
    expect(readThemePreference()).toBe("light");
  });

  it("切回 system 时移除 data-theme 属性，交由 prefers-color-scheme 接管", () => {
    applyThemePreference("dark");
    expect(document.documentElement.dataset.theme).toBe("dark");

    saveThemePreference("system");
    expect(document.documentElement.dataset.theme).toBeUndefined();
    expect(document.documentElement.hasAttribute("data-theme")).toBe(false);
    expect(window.localStorage.getItem(THEME_STORAGE_KEY)).toBe("system");
  });

  it("localStorage 仅写入外观偏好键，不含任何密钥或连接参数字段", () => {
    saveThemePreference("dark");

    expect(window.localStorage.length).toBe(1);
    expect(window.localStorage.key(0)).toBe(THEME_STORAGE_KEY);
  });
});
