import { render, screen } from "@testing-library/react";
import { afterEach, describe, expect, it } from "vitest";

import { App } from "./App";
import APP_SOURCE from "./App.tsx?raw";

afterEach(() => {
  window.history.replaceState(null, "", "/");
});

describe("App 入口", () => {
  it("访问 / 时渲染默认主页，不挂载任何样板页元素", async () => {
    render(<App />);

    // 等 AppInfoPanel 在无 Tauri 运行时的 jsdom 里落到错误态，避免异步更新漏到下一个用例。
    expect(await screen.findByRole("alert")).toBeInTheDocument();
    expect(screen.getByRole("heading", { level: 1, name: "zach-agent" })).toBeInTheDocument();
    expect(document.querySelector("[data-design-specimen]")).toBeNull();
  });

  it("specimen 参数不是 1 时同样不挂载样板页", async () => {
    window.history.replaceState(null, "", "/?specimen=true");
    render(<App />);

    expect(await screen.findByRole("alert")).toBeInTheDocument();
    expect(document.querySelector("[data-design-specimen]")).toBeNull();
  });

  it("开发态访问 /?specimen=1 时懒加载样板页，且不渲染默认主页", async () => {
    window.history.replaceState(null, "", "/?specimen=1");
    const { container } = render(<App />);

    expect(await screen.findByRole("group", { name: "主题" })).toBeInTheDocument();
    expect(container.querySelector("[data-design-specimen]")).not.toBeNull();
    expect(screen.queryByRole("heading", { level: 1, name: "zach-agent" })).not.toBeInTheDocument();
  });
});

// vitest 里 DEV 恒为 true，上面的用例测不到生产分支；这里锁住源码形态，产物本身由 CI 的 dist 检查兜底。
describe("App 对样板页的引用方式", () => {
  const source: string = APP_SOURCE;

  it("不静态 import 样板页模块", () => {
    expect(source).not.toMatch(/^\s*import\s[^;]*["']@\/features\/design-specimen/m);
  });

  it("只在 import.meta.env.DEV 为真的分支里用 lazy 动态 import", () => {
    expect(source).toMatch(
      /import\.meta\.env\.DEV\s*\?\s*lazy\(\s*\(\)\s*=>\s*import\(\s*["']@\/features\/design-specimen\//,
    );
    expect(source.match(/@\/features\/design-specimen/g)).toHaveLength(1);
  });
});
