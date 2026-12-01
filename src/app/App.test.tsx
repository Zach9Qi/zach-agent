import { render, screen } from "@testing-library/react";
import { afterEach, describe, expect, it } from "vitest";

import { App } from "./App";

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
