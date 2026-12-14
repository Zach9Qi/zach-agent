import { act, render, screen, waitFor, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { afterEach, describe, expect, it, vi } from "vitest";

import { App } from "./App";
import { pasteInto, resetDesktopTestEnv, setupDesktopMock } from "./tests/desktop-harness.test.helper";

afterEach(() => {
  resetDesktopTestEnv();
});

describe("App 入口与浏览器降级态", () => {
  it("无 Tauri 运行时访问 / 时渲染双栏降级工作台、隐藏三键且不挂载样板页", () => {
    render(<App />);

    expect(screen.getByRole("navigation", { name: "侧栏" })).toBeInTheDocument();
    expect(screen.getByRole("banner")).toBeInTheDocument();
    expect(screen.getByRole("heading", { level: 1, name: "当前为浏览器预览模式" })).toBeInTheDocument();
    expect(screen.getByRole("status")).toHaveTextContent("对话与本地工具仅在桌面应用中可用");
    expect(screen.queryByRole("button", { name: "最小化" })).not.toBeInTheDocument();
    expect(screen.queryByRole("button", { name: "最大化" })).not.toBeInTheDocument();
    expect(screen.queryByRole("button", { name: "关闭" })).not.toBeInTheDocument();
    expect(document.querySelector("[data-design-specimen]")).toBeNull();
  });

  it("挂载后为全局滚动容器绑定滚动条活跃状态，空闲超时及卸载后清理属性与监听", () => {
    vi.useFakeTimers();
    try {
      const { unmount } = render(<App />);
      const scroller = screen.getByRole("main").parentElement;
      expect(scroller).toBeInstanceOf(HTMLElement);
      if (!(scroller instanceof HTMLElement)) {
        throw new Error("未找到主滚动容器");
      }

      // 1. 触发 scroll 事件后立即打标 data-scrolling="true"，超过空闲时间后清除。
      scroller.dispatchEvent(new Event("scroll"));
      expect(scroller.getAttribute("data-scrolling")).toBe("true");
      vi.advanceTimersByTime(800);
      expect(scroller.hasAttribute("data-scrolling")).toBe(false);

      // 2. 再次滚动后卸载 App：立即移除属性并解绑捕获监听，后续孤立元素滚动不再打标。
      scroller.dispatchEvent(new Event("scroll"));
      expect(scroller.getAttribute("data-scrolling")).toBe("true");
      unmount();
      expect(scroller.hasAttribute("data-scrolling")).toBe(false);

      const detached = document.createElement("div");
      document.body.appendChild(detached);
      try {
        detached.dispatchEvent(new Event("scroll"));
        expect(detached.hasAttribute("data-scrolling")).toBe(false);
      } finally {
        detached.remove();
      }
    } finally {
      vi.useRealTimers();
    }
  });

  it("设置入口可用且展示浏览器预览模式提示", async () => {
    render(<App />);

    expect(screen.getByRole("button", { name: "设置" })).toBeEnabled();
    expect(screen.getByRole("heading", { level: 1, name: "当前为浏览器预览模式" })).toBeInTheDocument();
  });

  it("specimen 参数不是 1 时同样不挂载样板页", () => {
    window.history.replaceState(null, "", "/?specimen=true");
    render(<App />);

    expect(screen.getByRole("heading", { level: 1, name: "当前为浏览器预览模式" })).toBeInTheDocument();
    expect(document.querySelector("[data-design-specimen]")).toBeNull();
  });

  it("开发态访问 /?specimen=1 时懒加载样板页，且不渲染默认工作台", async () => {
    window.history.replaceState(null, "", "/?specimen=1");
    const { container } = render(<App />);

    expect(await screen.findByRole("group", { name: "主题" }, { timeout: 5_000 })).toBeInTheDocument();
    expect(container.querySelector("[data-design-specimen]")).not.toBeNull();
    expect(screen.queryByRole("heading", { level: 1, name: "当前为浏览器预览模式" })).not.toBeInTheDocument();
  });
});

describe("App 桌面工作台：窗口壳层与冷启动降级", () => {
  it("Windows 渲染三键，macOS 隐藏三键并在统一顶栏保留拖拽区、侧栏开关且不触发窗口最大化查询", async () => {
    const harness = setupDesktopMock({ platform: "macos", apiKeyConfigured: true });
    render(<App />);

    await screen.findByRole("heading", { level: 1, name: "开始新对话" });
    expect(screen.queryByRole("button", { name: "最小化" })).not.toBeInTheDocument();
    expect(screen.getByRole("banner")).toHaveAttribute("data-tauri-drag-region");

    await userEvent.setup({ delay: null }).click(screen.getByRole("button", { name: "收起侧栏" }));
    expect(screen.queryByRole("navigation", { name: "侧栏" })).not.toBeInTheDocument();
    expect(screen.getByRole("banner")).toHaveAttribute("data-tauri-drag-region");
    expect(screen.getByRole("button", { name: "展开侧栏" })).toBeInTheDocument();

    act(() => {
      window.dispatchEvent(new Event("resize"));
    });
    expect(
      harness.invoke.mock.calls.filter(
        ([cmd]) => cmd.startsWith("plugin:window|") && cmd !== "plugin:window|set_background_color",
      ),
    ).toEqual([]);
  });

  it("对话页与设置页的顶栏和窗口三键位于滚动区之外，滚动区只包住正文", async () => {
    setupDesktopMock({ platform: "windows", apiKeyConfigured: true });
    render(<App />);
    await screen.findByRole("heading", { level: 1, name: "开始新对话" });

    function expectChromeOutsideScroll() {
      // 设置页正文大标题的 <header> 也会被识别为 banner，按拖拽区属性取窗口统一顶栏。
      const banner = screen
        .getAllByRole("banner")
        .find((node) => node.hasAttribute("data-tauri-drag-region"));
      expect(banner).toBeDefined();
      if (!banner) return;
      const visibleSheets = Array.from(document.querySelectorAll("[data-canvas-sheet]")).filter(
        (node) => node.closest("[hidden]") === null,
      );
      expect(visibleSheets).toHaveLength(1);
      const sheet = visibleSheets[0];
      const scroll = sheet?.querySelector("[data-canvas-scroll]");
      expect(scroll).not.toBeNull();
      expect(banner.closest("[data-canvas-scroll]")).toBeNull();
      expect(banner.closest("[data-canvas-sheet]")).toBeNull();
      expect(screen.getByRole("button", { name: "关闭" }).closest("[data-canvas-scroll]")).toBeNull();
      expect(scroll?.querySelector("main")).not.toBeNull();
    }

    expectChromeOutsideScroll();
    await userEvent.setup({ delay: null }).click(screen.getByRole("button", { name: "设置" }));
    await screen.findByRole("heading", { level: 1, name: "通用" });
    expectChromeOutsideScroll();
  });

  it("桌面冷启动 get_runtime_status 与 get_security_policy 拒绝时，macOS 回退隐藏三键且设置页退出 loading 展示读取失败 alert", async () => {
    const user = userEvent.setup({ delay: null });
    const uaSpy = vi.spyOn(window.navigator, "userAgent", "get");
    uaSpy.mockReturnValue("Mozilla/5.0 (Macintosh; Intel Mac OS X 14_5)");
    try {
      setupDesktopMock({
        failRuntimeStatus: {
          code: "STORAGE_ERROR",
          message: "connection.json 损坏",
          retryable: false,
        },
        failSecurityPolicy: {
          code: "STORAGE_ERROR",
          message: "policy.json 损坏",
          retryable: false,
        },
      });
      render(<App />);

      // 等冷启动失败生效，macOS 回退态保留统一顶栏拖拽区且不渲染 Windows 三键。
      await waitFor(() => {
        expect(screen.getByRole("banner")).toHaveAttribute("data-tauri-drag-region");
        expect(screen.queryByRole("button", { name: "最小化" })).not.toBeInTheDocument();
        expect(screen.queryByRole("button", { name: "最大化" })).not.toBeInTheDocument();
        expect(screen.queryByRole("button", { name: "关闭" })).not.toBeInTheDocument();
      });

      await user.click(screen.getByRole("button", { name: "设置" }));
      await user.click(screen.getByRole("tab", { name: "模型广场" }));
      expect(screen.queryByText("正在读取服务商配置")).toBeNull();
      expect(await screen.findByRole("alert")).toHaveTextContent(
        "无法读取服务商配置：connection.json 损坏",
      );

      await user.click(screen.getByRole("tab", { name: "安全与权限" }));
      expect(screen.queryByText("正在读取持久化安全策略")).toBeNull();
      expect(await screen.findByRole("alert")).toHaveTextContent(
        "无法读取安全策略：policy.json 损坏",
      );
    } finally {
      uaSpy.mockRestore();
    }
  });

  it("顶层跨面板协调：保存密钥经 onApiKeyReady 仅清除 MISSING_API_KEY、切设置作废在途回退预览、返回刷新上下文详情", async () => {
    const user = userEvent.setup({ delay: null });
    const harness = setupDesktopMock({
      apiKeyConfigured: false,
      initialSessions: [
        { id: "s-1", title: "缺密钥会话", approvalMode: "auto_edit", createdAtMs: 2000, updatedAtMs: 2000, isActive: false },
        { id: "s-2", title: "工作区报错会话", approvalMode: "auto_edit", createdAtMs: 1000, updatedAtMs: 1000, isActive: false },
      ],
      initialMessages: {
        "s-1": [
          { id: "m-1", role: "user", content: "旧提问一", createdAtMs: 2000 },
          { id: "m-1a", role: "assistant", content: "旧回答一", createdAtMs: 2001, status: "completed" },
        ],
        "s-2": [{ id: "m-2", role: "user", content: "旧提问二", createdAtMs: 1000 }],
      },
    });
    render(<App />);

    await screen.findByText("旧回答一");

    // 1. s-1 触发 MISSING_API_KEY，s-2 触发 INVALID_WORKSPACE，切回 s-1 发起挂起的 preview_rewind。
    harness.failNextSend = { code: "MISSING_API_KEY", message: "请先在设置中配置密钥", retryable: false };
    await pasteInto(screen.getByLabelText("输入消息"), "s1 发送", user);
    await user.click(screen.getByRole("button", { name: "发送" }));
    expect(await screen.findByRole("alert")).toHaveTextContent("尚未配置 API 密钥");

    await user.click(screen.getByRole("button", { name: "工作区报错会话" }));
    await screen.findByText("旧提问二");
    harness.failNextSend = { code: "INVALID_WORKSPACE", message: "目录已删除", retryable: false };
    await pasteInto(screen.getByLabelText("输入消息"), "s2 发送", user);
    await user.click(screen.getByRole("button", { name: "发送" }));
    expect(await screen.findByRole("alert")).toHaveTextContent("工作区路径不可用");

    await user.click(screen.getByRole("button", { name: "缺密钥会话" }));
    await screen.findByText("旧回答一");
    harness.deferNextPreviewRewind = true;
    await user.click(screen.getByRole("button", { name: "回退到此消息" }));

    // 2. 切往设置作废在途回退预览；保存密钥触发 onApiKeyReady 清除 s-1 的 MISSING_API_KEY。
    await user.click(screen.getByRole("button", { name: "设置" }));
    await act(async () => {
      harness.resolveDeferredPreviewRewind?.();
      await Promise.resolve();
    });
    await user.click(screen.getByRole("tab", { name: "模型广场" }));
    await user.click(screen.getByRole("button", { name: "编辑 Anthropic 默认" }));
    const dialog = screen.getByRole("dialog", { name: "编辑服务商：Anthropic 默认" });
    await pasteInto(within(dialog).getByLabelText("API 密钥"), "sk-ant-valid-123", user);
    await user.click(within(dialog).getByRole("button", { name: "保存配置" }));
    expect(await screen.findByText("配置已保存，已同步 2 个模型")).toBeVisible();

    const detailCallsBeforeReturn = harness.invoke.mock.calls.filter(
      ([cmd]) => cmd === "get_session_detail",
    ).length;

    // 3. 返回对话：刷新当前会话上下文详情、作废的预览不突弹、s-1 缺密钥已清除且 s-2 工作区报错保留。
    await user.click(screen.getByRole("button", { name: "返回对话" }));
    await screen.findByText("旧回答一");
    await waitFor(() => {
      expect(
        harness.invoke.mock.calls.filter(([cmd]) => cmd === "get_session_detail").length,
      ).toBe(detailCallsBeforeReturn + 1);
    });
    expect(screen.queryByRole("dialog")).toBeNull();
    expect(screen.queryByRole("alert")).toBeNull();

    await user.click(screen.getByRole("button", { name: "工作区报错会话" }));
    await screen.findByText("旧提问二");
    expect(screen.getByRole("alert")).toHaveTextContent("工作区路径不可用：目录已删除");
  });

  it("输入舱预设胶囊齿轮直达设置「指令与技能」，新建预设后返回对话即时同步切换列表", async () => {
    const user = userEvent.setup({ delay: null });
    setupDesktopMock();
    render(<App />);

    const presetTrigger = await screen.findByRole("button", { name: /^角色预设：/ });
    await user.click(presetTrigger);

    const settingsShortcut = screen.getByRole("button", { name: "管理指令与预设" });
    await user.click(settingsShortcut);

    expect(screen.getByRole("tab", { name: "指令与技能" })).toHaveAttribute("aria-selected", "true");
    expect(await screen.findByText("内置只读")).toBeVisible();

    await user.click(screen.getByRole("button", { name: "新建预设" }));
    const createDialog = screen.getByRole("dialog", { name: "新建角色预设" });
    await pasteInto(within(createDialog).getByLabelText("预设名称"), "架构顾问", user);
    await pasteInto(within(createDialog).getByLabelText("简要说明"), "系统设计与边界拆解", user);
    await pasteInto(
      within(createDialog).getByLabelText("角色提示词正文（Markdown）"),
      "Focus on boundaries.",
      user,
    );
    await user.click(within(createDialog).getByRole("button", { name: "创建预设" }));

    expect(await screen.findByText("架构顾问")).toBeVisible();

    await user.click(screen.getByRole("button", { name: "返回对话" }));
    const refreshedTrigger = await screen.findByRole("button", { name: /^角色预设：/ });
    await user.click(refreshedTrigger);
    expect(screen.getByRole("radio", { name: /架构顾问/ })).toBeVisible();
  });

  it("工作区路径与安全策略键大小写或尾斜杠不同时，切换内容信任仍会触发提示词资产刷新", async () => {
    const user = userEvent.setup({ delay: null });
    const harness = setupDesktopMock({
      initialSessions: [
        {
          id: "s-trust",
          title: "等价路径会话",
          workspaceRoot: "c:\\repo\\app\\",
          approvalMode: "auto_edit",
          createdAtMs: 1000,
          updatedAtMs: 1000,
          isActive: true,
        },
      ],
      initialMessages: {
        "s-trust": [{ id: "m1", role: "user", content: "hi", createdAtMs: 1000 }],
      },
      initialPolicy: {
        defaultMode: "auto_edit",
        protectedPaths: [],
        defaultProtectedPaths: [],
        workspaceTrust: {
          "C:\\repo\\app": {
            commandPrefixes: [],
            extraDirs: [],
            allowedTools: [],
            contentTrust: "untrusted",
          },
        },
      },
    });
    render(<App />);

    await screen.findByText("hi");
    await user.click(screen.getByRole("button", { name: "设置" }));
    await screen.findByRole("tab", { name: "指令与技能" });
    await waitFor(() => {
      expect(
        harness.invoke.mock.calls.some(([cmd]) => cmd === "get_prompt_assets_snapshot"),
      ).toBe(true);
    });
    const beforeRefreshCount = harness.invoke.mock.calls.filter(
      ([cmd]) => cmd === "get_prompt_assets_snapshot",
    ).length;

    await user.click(screen.getByRole("tab", { name: "安全与权限" }));
    await user.click(await screen.findByRole("button", { name: "设为已信任" }));

    await waitFor(() => {
      expect(
        harness.invoke.mock.calls.filter(([cmd]) => cmd === "get_prompt_assets_snapshot").length,
      ).toBeGreaterThan(beforeRefreshCount);
    });
  });
});
