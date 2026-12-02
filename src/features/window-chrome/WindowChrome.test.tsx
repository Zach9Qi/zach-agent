import { render, screen } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { afterEach, describe, expect, it, vi } from "vitest";

import { Sidebar } from "./Sidebar";
import { TitleBar } from "./TitleBar";

interface TauriTestWindow extends Window {
  isTauri?: boolean;
  __TAURI_INTERNALS__?: {
    invoke: (cmd: string, args?: unknown) => Promise<unknown>;
    metadata: {
      currentWindow: { label: string };
      currentWebview: { label: string; windowLabel: string };
    };
  };
}

afterEach(() => {
  const win = window as TauriTestWindow;
  delete win.isTauri;
  delete win.__TAURI_INTERNALS__;
});

describe("TitleBar 跨平台顶栏", () => {
  it("Windows 桌面端渲染最小化、最大化、关闭三键并挂接拖拽区", async () => {
    const invoke = vi.fn().mockResolvedValue(undefined);
    const win = window as TauriTestWindow;
    win.isTauri = true;
    win.__TAURI_INTERNALS__ = {
      invoke,
      metadata: {
        currentWindow: { label: "main" },
        currentWebview: { label: "main", windowLabel: "main" },
      },
    };

    render(<TitleBar title="新对话" platform="windows" isDesktop />);

    const banner = screen.getByRole("banner");
    expect(banner).toHaveAttribute("data-tauri-drag-region");
    expect(banner).toHaveClass("surface-glass");

    const minBtn = screen.getByRole("button", { name: "最小化" });
    const maxBtn = screen.getByRole("button", { name: "最大化" });
    const closeBtn = screen.getByRole("button", { name: "关闭" });

    expect(minBtn).toHaveClass("rounded-none", "hover:bg-fill-hover");
    expect(closeBtn).toHaveClass("rounded-none", "hover:bg-danger", "hover:text-on-danger");
    expect(minBtn).not.toHaveAttribute("data-tauri-drag-region");
    expect(minBtn.querySelector("svg")).not.toBeNull();
    expect(maxBtn.querySelector("svg")).not.toBeNull();
    expect(closeBtn.querySelector("svg")).not.toBeNull();

    await userEvent.click(minBtn);
    await userEvent.click(maxBtn);
    await userEvent.click(closeBtn);

    expect(invoke.mock.calls.map(([cmd]) => cmd)).toEqual([
      "plugin:window|minimize",
      "plugin:window|toggle_maximize",
      "plugin:window|close",
    ]);
  });

  it("macOS 隐藏三键，左栏收折后在展开按钮前追加 72px 安全距", async () => {
    const onExpand = vi.fn();
    render(
      <TitleBar
        title="新对话"
        platform="macos"
        isDesktop
        sidebarCollapsed
        onExpandSidebar={onExpand}
      />,
    );

    const banner = screen.getByRole("banner");
    expect(banner).toHaveClass("pl-[72px]");
    expect(banner).toHaveAttribute("data-tauri-drag-region");
    expect(screen.queryByRole("button", { name: "最小化" })).not.toBeInTheDocument();
    expect(screen.queryByRole("button", { name: "最大化" })).not.toBeInTheDocument();
    expect(screen.queryByRole("button", { name: "关闭" })).not.toBeInTheDocument();

    const expandButton = screen.getByRole("button", { name: "展开侧栏" });
    await userEvent.click(expandButton);
    expect(onExpand).toHaveBeenCalledOnce();
  });

  it("非 Tauri 浏览器预览自动隐藏三键", () => {
    render(<TitleBar title="新对话" platform={null} isDesktop={false} />);

    expect(screen.queryByRole("button", { name: "最小化" })).not.toBeInTheDocument();
    expect(screen.queryByRole("button", { name: "最大化" })).not.toBeInTheDocument();
    expect(screen.queryByRole("button", { name: "关闭" })).not.toBeInTheDocument();
  });
});

describe("Sidebar 通顶左栏", () => {
  it("macOS 顶部预留 72px 交通灯安全距，底部三项禁用入口不可点击且设置可用", async () => {
    const onCollapse = vi.fn();
    const onNewSession = vi.fn();
    const onSelectChat = vi.fn();
    const onOpenSettings = vi.fn();

    render(
      <Sidebar
        platform="macos"
        view="chat"
        sessionTitle="新对话"
        onCollapse={onCollapse}
        onNewSession={onNewSession}
        onSelectChat={onSelectChat}
        onOpenSettings={onOpenSettings}
      />,
    );

    const nav = screen.getByRole("navigation", { name: "侧栏" });
    expect(nav).toHaveClass("bg-surface-sidebar", "border-r", "border-hairline");
    const dragBar = nav.querySelector("[data-tauri-drag-region]");
    expect(dragBar).not.toBeNull();
    expect(dragBar).toHaveClass("pl-[72px]");

    for (const label of ["知识库", "插件", "用量与审计"]) {
      const disabledRow = screen.getByRole("button", { name: new RegExp(label) });
      expect(disabledRow).toBeDisabled();
      expect(disabledRow).toHaveClass("disabled:pointer-events-none", "disabled:text-fg-tertiary");
      expect(disabledRow).toHaveAttribute("title", "后续版本开放");
    }

    await userEvent.click(screen.getByRole("button", { name: "新建会话" }));
    expect(onNewSession).toHaveBeenCalledOnce();

    await userEvent.click(screen.getByRole("button", { name: "设置" }));
    expect(onOpenSettings).toHaveBeenCalledOnce();

    await userEvent.click(screen.getByRole("button", { name: "收起侧栏" }));
    expect(onCollapse).toHaveBeenCalledOnce();
  });
});
