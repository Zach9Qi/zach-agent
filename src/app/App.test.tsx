import { act, fireEvent, render, screen, waitFor, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { afterEach, describe, expect, it, vi } from "vitest";

import type { TokenUsageDto } from "@/types/ipc-chat";

import { App } from "./App";
import APP_SOURCE from "./App.tsx?raw";
import { useRightPane, type RightPaneController } from "./hooks/use-right-pane";
import {
  resetDesktopTestEnv,
  setupDesktopMock,
  submitText,
} from "./tests/desktop-harness.test.helper";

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

  it("底部不渲染未开放占位入口且设置入口可用", async () => {
    render(<App />);

    for (const label of ["知识库", "插件", "用量与审计"]) {
      expect(screen.queryByRole("button", { name: new RegExp(label) })).not.toBeInTheDocument();
    }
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

describe("App 桌面工作台：窗口外观、冷启动与会话管理", () => {
  it("Windows 渲染三键，macOS 隐藏三键并在统一顶栏保留拖拽区、侧栏开关且不触发窗口最大化查询", async () => {
    const harness = setupDesktopMock({ platform: "macos", apiKeyConfigured: true });
    render(<App />);

    await screen.findByRole("heading", { level: 1, name: "开始新对话" });
    expect(screen.queryByRole("button", { name: "最小化" })).not.toBeInTheDocument();
    expect(screen.getByRole("banner")).toHaveAttribute("data-tauri-drag-region");

    await userEvent.click(screen.getByRole("button", { name: "收起侧栏" }));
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
    await userEvent.click(screen.getByRole("button", { name: "设置" }));
    await screen.findByRole("heading", { level: 1, name: "通用" });
    expectChromeOutsideScroll();
  });

  it("冷启动自动加载 sessions[0]，并支持快速切换防乱序（loadSeq）、行内重命名同步顶栏与安全删除", async () => {
    const now = Date.now();
    const yesterday = now - 24 * 60 * 60 * 1000;
    const earlier = now - 5 * 24 * 60 * 60 * 1000;
    const harness = setupDesktopMock({
      platform: "windows",
      apiKeyConfigured: true,
      initialSessions: [
        {
          id: "s-today",
          title: "今天的工作会话",
          model: "claude-sonnet-4-5",
          createdAtMs: now - 1000,
          updatedAtMs: now,
          isActive: false,
        },
        {
          id: "s-yesterday",
          title: "昨天的重构方案",
          model: "claude-sonnet-4-5",
          createdAtMs: yesterday,
          updatedAtMs: yesterday,
          isActive: false,
        },
        {
          id: "s-earlier",
          title: "更早的设计评审",
          createdAtMs: earlier,
          updatedAtMs: earlier,
          isActive: false,
        },
      ],
      initialMessages: {
        "s-today": [
          { id: "m1", role: "user", content: "今天进度如何", createdAtMs: now - 900 },
          {
            id: "m2",
            role: "assistant",
            content: "已完成存储层接入",
            createdAtMs: now,
            status: "completed",
          },
        ],
        "s-yesterday": [
          { id: "m3", role: "user", content: "昨天的方案详情", createdAtMs: yesterday - 100 },
          {
            id: "m4",
            role: "assistant",
            content: "这是昨天的完整回复",
            createdAtMs: yesterday,
            status: "completed",
          },
        ],
        "s-earlier": [
          { id: "m5", role: "user", content: "更早的评审记录", createdAtMs: earlier - 100 },
          {
            id: "m6",
            role: "assistant",
            content: "这是更早的最终结论",
            createdAtMs: earlier,
            status: "completed",
          },
        ],
      },
    });

    render(<App />);

    // 冷启动自动加载 sessions[0]。
    expect(await screen.findByText("已完成存储层接入")).toBeInTheDocument();
    expect(screen.getByRole("banner")).toHaveTextContent("今天的工作会话");

    // 模拟快速连续点击：s-yesterday 延迟返回，随后立刻点击 s-earlier 并先返回，验证旧回包不覆盖新选中会话。
    harness.deferDetailFor = new Set(["s-yesterday"]);
    await userEvent.click(screen.getByRole("button", { name: "昨天的重构方案" }));
    await userEvent.click(screen.getByRole("button", { name: "更早的设计评审" }));

    expect(await screen.findByText("这是更早的最终结论")).toBeInTheDocument();
    expect(screen.getByRole("banner")).toHaveTextContent("更早的设计评审");

    // 迟到的 s-yesterday 回包到达后不得覆盖当前画布。
    expect(harness.deferredDetails).toHaveLength(1);
    act(() => {
      harness.deferredDetails[0]?.resolve();
    });
    await waitFor(() => {
      expect(screen.getByText("这是更早的最终结论")).toBeInTheDocument();
    });
    expect(screen.queryByText("这是昨天的完整回复")).not.toBeInTheDocument();

    // 左栏行内重命名：先提交空白触发 INVALID_INPUT 并以 text-danger 展示，再提交合法标题并同步顶栏。
    await userEvent.click(screen.getByRole("button", { name: "重命名会话：更早的设计评审" }));
    const renameInput = screen.getByLabelText("编辑会话标题");
    await userEvent.clear(renameInput);
    await userEvent.type(renameInput, "   {enter}");

    const sidebar = screen.getByRole("navigation", { name: "侧栏" });
    const sidebarAlert = await within(sidebar).findByRole("alert");
    expect(sidebarAlert).toHaveTextContent("会话标题不能为空");

    await userEvent.clear(renameInput);
    await userEvent.type(renameInput, "最终架构定稿{enter}");
    await waitFor(() => {
      expect(screen.getByRole("banner")).toHaveTextContent("最终架构定稿");
    });
    expect(within(sidebar).queryByRole("alert")).not.toBeInTheDocument();

    // 删除当前选中会话：行内确认后从列表移除并回到空白新会话态。
    await userEvent.click(screen.getByRole("button", { name: "删除会话：最终架构定稿" }));
    await userEvent.click(screen.getByRole("button", { name: "确认删除" }));
    await waitFor(() => {
      expect(screen.getByRole("heading", { level: 1, name: "开始新对话" })).toBeInTheDocument();
    });
    expect(screen.queryByRole("button", { name: "最终架构定稿" })).not.toBeInTheDocument();
    expect(harness.deleteInputs).toEqual([{ sessionId: "s-earlier" }]);
  });

  it("T-055/T-073 输入舱下方展示会话总耗时、加权速率与缓存命中率，顶栏不再渲染缓存胶囊且切会话同步显隐", async () => {
    const now = Date.now();
    const cachedStep = (
      id: string,
      stepIndex: number,
      usage: TokenUsageDto,
      timing?: { durationMs?: number; firstTokenMs?: number; modelDurationMs?: number },
    ) => ({
      id,
      stepIndex,
      model: "claude-sonnet-4-5",
      durationMs: timing?.durationMs ?? 900,
      ...(timing?.firstTokenMs !== undefined ? { firstTokenMs: timing.firstTokenMs } : {}),
      ...(timing?.modelDurationMs !== undefined ? { modelDurationMs: timing.modelDurationMs } : {}),
      usage,
      toolCalls: [],
      status: "completed" as const,
    });
    setupDesktopMock({
      platform: "windows",
      apiKeyConfigured: true,
      initialSessions: [
        { id: "s-cache", title: "缓存会话", createdAtMs: now - 10, updatedAtMs: now, isActive: false },
        { id: "s-plain", title: "无缓存会话", createdAtMs: now - 20, updatedAtMs: now - 20, isActive: false },
        { id: "s-text", title: "纯文本会话", createdAtMs: now - 30, updatedAtMs: now - 30, isActive: false },
      ],
      initialMessages: {
        "s-cache": [
          { id: "c-u1", role: "user", content: "第一轮", createdAtMs: now - 10 },
          {
            id: "c-a1",
            role: "assistant",
            content: "第一轮完成",
            createdAtMs: now - 5,
            status: "completed",
            steps: [
              cachedStep(
                "run-c1:step:0",
                0,
                {
                  inputTokens: 900,
                  outputTokens: 200,
                  cacheReadTokens: 420,
                  cacheCreationTokens: 80,
                },
                { durationMs: 1_500, firstTokenMs: 400, modelDurationMs: 1_400 },
              ),
              cachedStep(
                "run-c1:step:1",
                1,
                { inputTokens: 200, outputTokens: 100 },
                { durationMs: 1_700, firstTokenMs: 300, modelDurationMs: 1_300 },
              ),
            ],
          },
          { id: "c-u2", role: "user", content: "第二轮", createdAtMs: now - 3 },
          {
            id: "c-a2",
            role: "assistant",
            content: "第二轮完成",
            createdAtMs: now,
            status: "completed",
            steps: [
              cachedStep(
                "run-c2:step:0",
                0,
                { inputTokens: 1500, outputTokens: 30, cacheReadTokens: 1000 },
                { durationMs: 900 },
              ),
            ],
          },
        ],
        "s-plain": [
          { id: "p-u1", role: "user", content: "无缓存", createdAtMs: now - 25 },
          {
            id: "p-a1",
            role: "assistant",
            content: "无缓存回复",
            createdAtMs: now - 20,
            status: "completed",
            steps: [cachedStep("run-p1:step:0", 0, { inputTokens: 300, outputTokens: 20 }, { durationMs: 900 })],
          },
        ],
        "s-text": [
          { id: "t-u1", role: "user", content: "纯文本", createdAtMs: now - 35 },
          { id: "t-a1", role: "assistant", content: "无步骤回复", createdAtMs: now - 30, status: "completed" },
        ],
      },
    });

    render(<App />);
    const banner = screen.getByRole("banner");
    await waitFor(() => {
      expect(banner).toHaveTextContent("缓存会话");
      expect(screen.getByRole("region", { name: "会话统计" })).toBeVisible();
    });
    // 顶栏不再承载缓存命中率胶囊。
    expect(banner.querySelector("[data-session-cache]")).toBeNull();

    const metricsBar = screen.getByRole("region", { name: "会话统计" });
    expect(metricsBar.closest("[data-composer-dock]")).not.toBeNull();
    const durationEl = metricsBar.querySelector("[data-session-duration]") as HTMLElement;
    const rateEl = metricsBar.querySelector("[data-session-rate]") as HTMLElement;
    const cacheEl = metricsBar.querySelector("[data-session-cache]") as HTMLElement;
    expect(durationEl).toHaveTextContent("耗时 4.1s");
    expect(durationEl).toHaveAttribute("title", "本会话累计执行耗时 4.1s（统计 3 步）");
    expect(rateEl).toHaveTextContent("150 tok/s");
    expect(rateEl).toHaveAttribute(
      "title",
      "本会话平均速率 150.0 tok/s：下行 300 / 纯生成 2.0s（统计 2 步）",
    );
    expect(cacheEl).toHaveTextContent("缓存命中 59%");
    expect(cacheEl).toHaveAttribute(
      "title",
      "本会话缓存命中 59%：缓存读 1,420 / 上行 2,400 · 缓存写 80（统计 2 步）",
    );

    // T-056：整会话统计与各回合汇总条本轮命中率共存且各自独立统计。
    const turnCaches = Array.from(document.querySelectorAll('[data-cache-scope="turn"]'));
    expect(turnCaches).toHaveLength(2);
    expect(turnCaches[0]).toHaveTextContent("缓存 47%");
    expect(turnCaches[0]).toHaveAttribute(
      "title",
      "本轮缓存命中 47%：缓存读 420 / 上行 900 · 缓存写 80（统计 1 步）",
    );
    expect(turnCaches[1]).toHaveTextContent("缓存 67%");
    expect(turnCaches[1]).toHaveAttribute(
      "title",
      "本轮缓存命中 67%：缓存读 1,000 / 上行 1,500（统计 1 步）",
    );

    // 切到仅含耗时的无缓存会话：隐藏缓存命中与速率，保留累计耗时。
    await userEvent.click(screen.getByRole("button", { name: "无缓存会话" }));
    await waitFor(() => {
      expect(screen.getByRole("banner")).toHaveTextContent("无缓存会话");
      expect(document.querySelector('[data-timeline-step="run-p1:step:0"]')).not.toBeNull();
    });
    const plainBar = screen.getByRole("region", { name: "会话统计" });
    expect(plainBar.querySelector("[data-session-duration]")).toHaveTextContent("耗时 900ms");
    expect(plainBar.querySelector("[data-session-rate]")).toBeNull();
    expect(plainBar.querySelector("[data-session-cache]")).toBeNull();
    expect(document.querySelector('[data-cache-scope="turn"]')).toBeNull();

    // 切到无步骤纯文本会话：整条会话统计信息带完全隐藏。
    await userEvent.click(screen.getByRole("button", { name: "纯文本会话" }));
    await waitFor(() => {
      expect(screen.getByRole("banner")).toHaveTextContent("纯文本会话");
      expect(screen.getByText("无步骤回复")).toBeVisible();
    });
    expect(screen.queryByRole("region", { name: "会话统计" })).toBeNull();
  });

  it("冷启动 list_sessions 返回前用户已主动点击新建会话，返回后不得劫持画布", async () => {
    const now = Date.now();
    const harness = setupDesktopMock({
      platform: "windows",
      apiKeyConfigured: true,
      deferInitialList: true,
      initialSessions: [
        {
          id: "s-existing",
          title: "已有历史会话",
          createdAtMs: now - 1000,
          updatedAtMs: now,
          isActive: false,
        },
      ],
      initialMessages: {
        "s-existing": [
          { id: "m1", role: "user", content: "历史消息", createdAtMs: now - 900 },
          {
            id: "m2",
            role: "assistant",
            content: "历史回复",
            createdAtMs: now,
            status: "completed",
          },
        ],
      },
    });

    render(<App />);
    await screen.findByRole("heading", { level: 1, name: "开始新对话" });

    // 用户在 list_sessions 尚未返回时已点击“新建会话”。
    await userEvent.click(screen.getByRole("button", { name: "新建会话" }));

    act(() => {
      harness.resolveDeferredList?.();
    });

    expect(await screen.findByRole("button", { name: "已有历史会话" })).toBeInTheDocument();
    expect(screen.getByRole("heading", { level: 1, name: "开始新对话" })).toBeInTheDocument();
    expect(screen.queryByText("历史回复")).not.toBeInTheDocument();
  });

  it("冷启动 list_sessions 返回前发起新会话发送并收到 ack，列表返回后合并保留全部历史且关闭 loading", async () => {
    const now = Date.now();
    const harness = setupDesktopMock({
      platform: "windows",
      apiKeyConfigured: true,
      deferInitialList: true,
      initialSessions: [
        {
          id: "s-hist-1",
          title: "历史会话一",
          createdAtMs: now - 5000,
          updatedAtMs: now - 5000,
          isActive: false,
        },
      ],
      initialMessages: {
        "s-hist-1": [
          { id: "mh-1", role: "user", content: "旧问题", createdAtMs: now - 5100 },
          {
            id: "mh-2",
            role: "assistant",
            content: "旧回答",
            createdAtMs: now - 5000,
            status: "completed",
          },
        ],
      },
    });

    render(<App />);
    await screen.findByRole("heading", { level: 1, name: "开始新对话" });

    // 冷启动 list_sessions 挂起期间直接发起新会话并完成 onAck。
    await submitText(screen.getByLabelText("输入消息"), "冷启动抢先提问");
    await waitFor(() => {
      expect(harness.channels.has("run-1")).toBe(true);
    });
    expect(screen.getByRole("button", { name: /^冷启动抢先提问/ })).toBeInTheDocument();

    // 冷启动 list_sessions 随后返回：历史会话必须合并展示且不劫持当前会话。
    act(() => {
      harness.resolveDeferredList?.();
    });
    expect(await screen.findByRole("button", { name: "历史会话一" })).toBeInTheDocument();
    expect(within(screen.getByLabelText("对话记录")).getByText("冷启动抢先提问")).toBeInTheDocument();
    expect(screen.queryByText("旧回答")).not.toBeInTheDocument();

    // 结束并删除全部会话后左栏显示“暂无历史会话”而非卡死在“正在加载会话”。
    harness.emit("run-1", {
      sessionId: "sess-1",
      runId: "run-1",
      seq: 0,
      type: "run_finished",
      outcome: "completed",
      usage: { inputTokens: 1, outputTokens: 1 },
      finishedAtMs: now,
    });
    await waitFor(() => {
      expect(screen.getByRole("button", { name: "删除会话：冷启动抢先提问" })).not.toBeDisabled();
    });
    await userEvent.click(screen.getByRole("button", { name: "删除会话：冷启动抢先提问" }));
    await userEvent.click(screen.getByRole("button", { name: "确认删除" }));
    await userEvent.click(screen.getByRole("button", { name: "删除会话：历史会话一" }));
    await userEvent.click(screen.getByRole("button", { name: "确认删除" }));

    expect(await screen.findByText("暂无历史会话")).toBeInTheDocument();
    expect(screen.queryByText("正在加载会话")).not.toBeInTheDocument();
  });

  it("重访已缓存会话期间 get_session_detail 尚未返回即发送并完成新消息，迟到的旧详情不得覆盖新轮次", async () => {
    const now = Date.now();
    const harness = setupDesktopMock({
      platform: "windows",
      apiKeyConfigured: true,
      initialSessions: [
        {
          id: "s-1",
          title: "会话一",
          createdAtMs: now - 2000,
          updatedAtMs: now - 1000,
          isActive: false,
        },
        {
          id: "s-2",
          title: "会话二",
          createdAtMs: now - 4000,
          updatedAtMs: now - 3000,
          isActive: false,
        },
      ],
      initialMessages: {
        "s-1": [
          { id: "m1", role: "user", content: "第一轮旧问", createdAtMs: now - 2000 },
          {
            id: "m2",
            role: "assistant",
            content: "第一轮旧答",
            createdAtMs: now - 1000,
            status: "completed",
          },
        ],
        "s-2": [
          { id: "m3", role: "user", content: "会话二提问", createdAtMs: now - 4000 },
          {
            id: "m4",
            role: "assistant",
            content: "会话二回复",
            createdAtMs: now - 3000,
            status: "completed",
          },
        ],
      },
    });

    render(<App />);
    expect(await screen.findByText("第一轮旧答")).toBeInTheDocument();

    // 切到会话二，再切回会话一时让 get_session_detail 挂起（捕获旧快照）。
    await userEvent.click(screen.getByRole("button", { name: "会话二" }));
    expect(await screen.findByText("会话二回复")).toBeInTheDocument();

    harness.deferDetailFor = new Set(["s-1"]);
    await userEvent.click(screen.getByRole("button", { name: "会话一" }));
    expect(harness.deferredDetails).toHaveLength(1);

    // 趁旧详情未返回，在会话一发出第二轮并快速完成。
    await submitText(screen.getByLabelText("输入消息"), "第二轮新问");
    await waitFor(() => {
      expect(harness.channels.has("run-1")).toBe(true);
    });
    harness.emit("run-1", {
      sessionId: "s-1",
      runId: "run-1",
      seq: 0,
      type: "text_delta",
      stepIndex: 0,
      blockIndex: 0,
      delta: "第二轮新答",
    });
    harness.emit("run-1", {
      sessionId: "s-1",
      runId: "run-1",
      seq: 1,
      type: "run_finished",
      outcome: "completed",
      usage: { inputTokens: 6, outputTokens: 6 },
      finishedAtMs: now,
    });
    expect(screen.getByText("第二轮新答")).toBeInTheDocument();

    // 迟到的旧快照回包到达后，绝不得把第二轮新问与新答抹掉。
    act(() => {
      harness.deferredDetails[0]?.resolve();
    });
    await waitFor(() => {
      expect(screen.getByText("第二轮新问")).toBeInTheDocument();
      expect(screen.getByText("第二轮新答")).toBeInTheDocument();
    });
  });

  it("桌面冷启动 get_runtime_status 与 get_security_policy 拒绝时，macOS 回退隐藏三键且设置页退出 loading 展示读取失败 alert", async () => {
    const user = userEvent.setup();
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

  it("list_sessions、get_session_detail（冷启动与切换）与 delete_session 拒绝时退出 loading 并在侧栏展示报错", async () => {
    const user = userEvent.setup();

    // 1. 冷启动 list_sessions 拒绝：侧栏退出加载态并展示 alert。
    setupDesktopMock({
      failNextListSessions: {
        code: "STORAGE_ERROR",
        message: "会话索引表不可读",
        retryable: false,
      },
    });
    const firstRender = render(<App />);
    const nav1 = screen.getByRole("navigation", { name: "侧栏" });
    expect(await within(nav1).findByRole("alert")).toHaveTextContent("会话索引表不可读");
    firstRender.unmount();

    // 2. 冷启动 list_sessions 成功但首个 get_session_detail 拒绝：退出 loading 并展示侧栏 alert。
    const harness2 = setupDesktopMock({
      initialSessions: [
        { id: "s-1", title: "会话一", createdAtMs: 2000, updatedAtMs: 2000, isActive: false },
        { id: "s-2", title: "会话二", createdAtMs: 1000, updatedAtMs: 1000, isActive: false },
      ],
      initialMessages: {
        "s-1": [{ id: "m-1", role: "user", content: "消息一", createdAtMs: 2000 }],
        "s-2": [{ id: "m-2", role: "user", content: "消息二", createdAtMs: 1000 }],
      },
      failNextDetail: {
        code: "STORAGE_ERROR",
        message: "冷启动读取会话详情失败",
        retryable: false,
      },
    });
    render(<App />);
    const nav2 = screen.getByRole("navigation", { name: "侧栏" });
    expect(await within(nav2).findByRole("alert")).toHaveTextContent("冷启动读取会话详情失败");
    expect(screen.queryByText("正在加载会话...")).toBeNull();

    // 3. 点击切换到会话二但 get_session_detail 拒绝：退出会话 loading 并展示侧栏 alert。
    harness2.failNextDetail = {
      code: "STORAGE_ERROR",
      message: "切换读取会话详情失败",
      retryable: false,
    };
    await user.click(within(nav2).getByRole("button", { name: "会话二" }));
    expect(await within(nav2).findByRole("alert")).toHaveTextContent("切换读取会话详情失败");
    expect(screen.queryByText("正在加载会话...")).toBeNull();

    // 4. 删除会话二但 delete_session 拒绝：会话保留在侧栏并展示侧栏 alert。
    harness2.failNextDelete = {
      code: "STORAGE_ERROR",
      message: "删除会话写入失败",
      retryable: false,
    };
    await user.click(within(nav2).getByRole("button", { name: "删除会话：会话二" }));
    await user.click(within(nav2).getByRole("button", { name: "确认删除" }));
    expect(await within(nav2).findByRole("alert")).toHaveTextContent("删除会话写入失败");
    await user.click(within(nav2).getByRole("button", { name: "取消删除" }));
    expect(within(nav2).getByRole("button", { name: "会话二" })).toBeInTheDocument();
  });

  it("回退全链路：预览失败保留转录、取消回焦、确认回填并聚焦输入框且清理 lastTerminal 缓存、首条回退保留会话与工作区", async () => {
    const user = userEvent.setup();
    const t1 = new Date(2026, 11, 9, 10, 0, 0).getTime();
    const t2 = new Date(2026, 11, 9, 10, 1, 0).getTime();

    const harness = setupDesktopMock({
      platform: "windows",
      apiKeyConfigured: true,
      initialSessions: [
        {
          id: "s-1",
          title: "多轮回退会话",
          model: "claude-sonnet-4-5",
          workspaceRoot: "/repo/demo",
          createdAtMs: t1,
          updatedAtMs: t2,
          isActive: false,
        },
        {
          id: "s-2",
          title: "对照会话",
          model: "claude-sonnet-4-5",
          createdAtMs: t1 - 10_000,
          updatedAtMs: t1 - 10_000,
          isActive: false,
        },
      ],
      initialMessages: {
        "s-1": [
          { id: "s-1:msg:0", role: "user", content: "第一轮提问", createdAtMs: t1 },
          {
            id: "s-1:msg:1",
            role: "assistant",
            content: "第一轮回答",
            createdAtMs: t2,
            status: "completed",
          },
        ],
        "s-2": [{ id: "s-2:msg:0", role: "user", content: "其他会话消息", createdAtMs: t1 }],
      },
    });
    harness.rewindPreviews = {
      "s-1:msg:2": {
        affectedFiles: [
          {
            displayPath: "src/index.ts",
            canonicalPath: "/repo/demo/src/index.ts",
            workspaceRoot: "/repo/demo",
            insideWorkspace: true,
            action: "restore",
          },
        ],
        hasTerminalExec: true,
      },
    };

    render(<App />);
    const main = screen.getByRole("main");
    expect(await within(main).findByText("第一轮回答")).toBeVisible();

    // 1. 发送第二轮并让该轮以 failed 终态结束，使 runsRef.lastTerminal 缓存该会话的失败快照。
    const composer = within(main).getByRole("textbox", { name: "输入消息" });
    await submitText(composer, "第二轮提问");
    await waitFor(() => expect(harness.channels.size).toBe(1));
    const [runId] = [...harness.channels.keys()];
    if (!runId) throw new Error("未找到活动 runId");
    const t3 = new Date(2026, 11, 9, 10, 2, 0).getTime();
    const t4 = new Date(2026, 11, 9, 10, 2, 15).getTime();
    harness.emit(runId, { sessionId: "s-1", runId, seq: 0, type: "run_started" });
    harness.emit(runId, {
      sessionId: "s-1",
      runId,
      seq: 1,
      type: "user_message_committed",
      messageId: "s-1:msg:2",
      turnSeq: 2,
      createdAtMs: t3,
    });
    // 同步 harness 持久化表中的用户消息 ID，模拟后端权威落盘。
    const persistedS1 = harness.messagesBySession.get("s-1");
    if (!persistedS1) throw new Error("未找到会话 s-1 消息列表");
    persistedS1[persistedS1.length - 1] = {
      id: "s-1:msg:2",
      role: "user",
      content: "第二轮提问",
      createdAtMs: t3,
    };
    harness.emit(runId, {
      sessionId: "s-1",
      runId,
      seq: 2,
      type: "run_finished",
      outcome: "failed",
      finishedAtMs: t4,
      usage: { inputTokens: 10, outputTokens: 0 },
      error: { code: "PROVIDER_ERROR", message: "第二轮上游超时", retryable: true },
    });

    expect(await within(main).findByRole("alert")).toHaveTextContent("第二轮上游超时");

    // 2. preview_rewind 失败时在会话内展示错误且保留当前全部消息，不打开弹窗。
    harness.failNextPreviewRewind = {
      code: "STORAGE_ERROR",
      message: "读取快照表失败",
      retryable: false,
    };
    const rewindBtnsAfterFail = within(main).getAllByRole("button", { name: "回退到此消息" });
    expect(rewindBtnsAfterFail).toHaveLength(2);
    const secondTurnRewindBtn = rewindBtnsAfterFail[1];
    if (!secondTurnRewindBtn) throw new Error("未找到第二轮回退按钮");
    await user.click(secondTurnRewindBtn);

    expect(await within(main).findByRole("alert")).toHaveTextContent("读取快照表失败");
    expect(screen.queryByRole("dialog")).toBeNull();
    expect(within(main).getByText("第二轮提问")).toBeVisible();

    // 3. 异步延迟返回 preview_rewind 后打开弹窗：默认焦点在「取消」，点击取消仍准确回焦原按钮且不调用 rewind_session。
    harness.deferNextPreviewRewind = true;
    await user.click(secondTurnRewindBtn);
    expect(secondTurnRewindBtn).toHaveFocus();
    await act(async () => {
      harness.resolveDeferredPreviewRewind?.();
      await Promise.resolve();
    });
    const dialog1 = await screen.findByRole("dialog", { name: "回退到此消息" });
    expect(within(dialog1).getByRole("button", { name: "取消" })).toHaveFocus();
    expect(within(dialog1).getByText("src/index.ts")).toBeVisible();
    expect(within(dialog1).getByText("恢复原内容")).toBeVisible();
    await user.click(within(dialog1).getByRole("button", { name: "取消" }));
    expect(screen.queryByRole("dialog")).toBeNull();
    expect(secondTurnRewindBtn).toHaveFocus();
    expect(harness.rewindSessionInputs).toHaveLength(0);

    // 4. 确认回退第二轮：消息被截断、原文回填到输入框、焦点落入输入框（不被 Dialog previousFocusRef 抢回）。
    await user.click(secondTurnRewindBtn);
    const dialog2 = await screen.findByRole("dialog", { name: "回退到此消息" });
    await user.click(within(dialog2).getByRole("button", { name: "确认回退" }));

    await waitFor(() => {
      expect(screen.queryByRole("dialog")).toBeNull();
    });
    expect(harness.rewindSessionInputs).toEqual([{ sessionId: "s-1", messageId: "s-1:msg:2" }]);
    const transcript = within(main).getByLabelText("对话记录");
    expect(within(transcript).queryByText("第二轮提问")).toBeNull();
    expect(within(transcript).getByText("第一轮回答")).toBeVisible();
    expect(composer).toHaveValue("第二轮提问");
    expect(composer).toHaveFocus();

    // 5. 切到对照会话再切回 s-1：lastTerminal 已被清理，已回退的失败轮次与报错不再复活。
    const nav = screen.getByRole("navigation", { name: "侧栏" });
    await user.click(within(nav).getByRole("button", { name: "对照会话" }));
    expect(await within(main).findByText("其他会话消息")).toBeVisible();
    await user.click(within(nav).getByRole("button", { name: "多轮回退会话" }));
    expect(await within(main).findByText("第一轮回答")).toBeVisible();
    expect(within(within(main).getByLabelText("对话记录")).queryByText("第二轮提问")).toBeNull();
    expect(within(main).queryByRole("alert")).toBeNull();

    // 6. 回退第 1 条用户消息：消息回到空态、原文回填并聚焦输入框，但保留当前会话与工作区绑定。
    const firstRewindBtn = within(main).getByRole("button", { name: "回退到此消息" });
    await user.click(firstRewindBtn);
    const dialog3 = await screen.findByRole("dialog", { name: "回退到此消息" });
    expect(within(dialog3).getByText("本次回退不涉及文件变更（仅回退对话）")).toBeVisible();
    await user.click(within(dialog3).getByRole("button", { name: "确认回退" }));

    await waitFor(() => {
      expect(screen.queryByRole("dialog")).toBeNull();
    });
    expect(within(main).getByRole("heading", { level: 1, name: "开始新对话" })).toBeVisible();
    expect(within(nav).getByRole("button", { name: "多轮回退会话" })).toBeInTheDocument();
    expect(within(main).getByRole("button", { name: /当前工作区：.*demo/ })).toBeVisible();
    expect(within(screen.getByRole("banner")).queryByText("demo")).toBeNull();
    expect(composer).toHaveValue("第一轮提问");
    expect(composer).toHaveFocus();

    // 7. 完成回退后进入设置页再返回对话：不应再次抢焦输入框。
    await user.click(within(nav).getByRole("button", { name: "设置" }));
    expect(await screen.findByRole("button", { name: "返回对话" })).toBeVisible();
    await user.click(screen.getByRole("button", { name: "返回对话" }));
    const remountedComposer = await within(screen.getByRole("main")).findByRole("textbox", {
      name: "输入消息",
    });
    expect(remountedComposer).not.toHaveFocus();
  });

  it("回退预览竞态防护：在途禁发、切设置作废迟到返回/报错、取消预览不抹除既有缺密钥报错", async () => {
    const user = userEvent.setup();
    const t1 = new Date(2026, 11, 9, 11, 0, 0).getTime();
    const t2 = new Date(2026, 11, 9, 11, 0, 10).getTime();

    const harness = setupDesktopMock({
      platform: "windows",
      apiKeyConfigured: false,
      initialSessions: [
        {
          id: "s-race",
          title: "竞态防护会话",
          model: "claude-sonnet-4-5",
          createdAtMs: t1,
          updatedAtMs: t2,
          isActive: false,
        },
      ],
      initialMessages: {
        "s-race": [
          { id: "s-race:msg:0", role: "user", content: "初始提问", createdAtMs: t1 },
          {
            id: "s-race:msg:1",
            role: "assistant",
            content: "初始回答",
            createdAtMs: t2,
            status: "completed",
          },
        ],
      },
    });

    render(<App />);
    const main = screen.getByRole("main");
    expect(await within(main).findByText("初始回答")).toBeVisible();

    // 1. 先触发 MISSING_API_KEY 报错（保留「前往设置」横幅）。
    const composer = within(main).getByRole("textbox", { name: "输入消息" });
    await submitText(composer, "带草稿尝试发送");
    expect(await within(main).findByRole("alert")).toHaveTextContent("尚未配置 API 密钥");

    // 2. 查看回退预览后点取消：不得抹除原有的 MISSING_API_KEY 横幅。
    await user.click(within(main).getByRole("button", { name: "回退到此消息" }));
    const previewDialog = await screen.findByRole("dialog", { name: "回退到此消息" });
    await user.click(within(previewDialog).getByRole("button", { name: "取消" }));
    expect(screen.queryByRole("dialog")).toBeNull();
    expect(within(main).getByRole("alert")).toHaveTextContent("尚未配置 API 密钥");

    // 3. preview_rewind 在途期间：发送按钮禁用，且进入设置后迟到的 resolve 不得在返回后突弹旧弹窗。
    harness.deferNextPreviewRewind = true;
    await user.click(within(main).getByRole("button", { name: "回退到此消息" }));
    expect(within(main).getByRole("button", { name: "发送" })).toBeDisabled();

    const nav = screen.getByRole("navigation", { name: "侧栏" });
    await user.click(within(nav).getByRole("button", { name: "设置" }));
    expect(await screen.findByRole("button", { name: "返回对话" })).toBeVisible();
    await act(async () => {
      harness.resolveDeferredPreviewRewind?.();
      await Promise.resolve();
    });
    await user.click(screen.getByRole("button", { name: "返回对话" }));
    expect(await within(screen.getByRole("main")).findByText("初始回答")).toBeVisible();
    expect(screen.queryByRole("dialog")).toBeNull();

    // 4. preview_rewind 在途时切入设置后迟到的 reject 同样被静默作废，不篡改会话原错误。
    harness.deferNextPreviewRewind = true;
    await user.click(
      within(screen.getByRole("main")).getByRole("button", { name: "回退到此消息" }),
    );
    await user.click(within(screen.getByRole("navigation", { name: "侧栏" })).getByRole("button", { name: "设置" }));
    expect(await screen.findByRole("button", { name: "返回对话" })).toBeVisible();
    await act(async () => {
      harness.rejectDeferredPreviewRewind?.({
        code: "STORAGE_ERROR",
        message: "迟到的过期预览失败",
        retryable: false,
      });
      await Promise.resolve();
    });
    await user.click(screen.getByRole("button", { name: "返回对话" }));
    const alertAfterReturn = await within(screen.getByRole("main")).findByRole("alert");
    expect(alertAfterReturn).toHaveTextContent("尚未配置 API 密钥");
    expect(alertAfterReturn).not.toHaveTextContent("迟到的过期预览失败");
  });
});

describe("App 对样板页的引用方式", () => {
  const source: string = APP_SOURCE;

  it("不静态 import 样板页模块", () => {
    expect(source).not.toMatch(/^\s*import\s[^;]*["']@\/dev\/design-specimen/m);
    expect(source).not.toMatch(/^\s*import\s[^;]*["']@\/dev\/right-pane-preview/m);
  });

  it("只在 import.meta.env.DEV 为真的分支里用 lazy 动态 import", () => {
    expect(source).toMatch(
      /import\.meta\.env\.DEV\s*\?\s*lazy\(\s*\(\)\s*=>\s*import\(\s*["']@\/dev\/design-specimen\//,
    );
    expect(source.match(/@\/dev\/design-specimen/g)).toHaveLength(1);
    expect(source).toMatch(
      /import\.meta\.env\.DEV\s*\?\s*lazy\(\s*\(\)\s*=>\s*import\(\s*["']@\/dev\/right-pane-preview\//,
    );
    expect(source.match(/@\/dev\/right-pane-preview/g)).toHaveLength(1);
  });
});

describe("T-087 三栏工作台右/底双停靠、1320px 双向互斥与设置页保活", () => {
  const initialInnerWidth = window.innerWidth;
  const initialInnerHeight = window.innerHeight;

  function setWindowWidth(width: number) {
    Object.defineProperty(window, "innerWidth", { value: width, configurable: true });
  }

  function setWindowHeight(height: number) {
    Object.defineProperty(window, "innerHeight", { value: height, configurable: true });
  }

  afterEach(() => {
    setWindowWidth(initialInnerWidth);
    setWindowHeight(initialInnerHeight);
  });

  it("默认路径注册终端模块但冷启动保持收起、零主动 terminal_create 且不污染 localStorage，展开后接入真终端与顶栏呼吸点", async () => {
    const user = userEvent.setup();
    setWindowWidth(1400);
    const harness = setupDesktopMock({
      platform: "windows",
      apiKeyConfigured: true,
      initialSessions: [
        {
          id: "s-term-1",
          title: "终端联动会话",
          createdAtMs: 1000,
          updatedAtMs: 2000,
          isActive: false,
        },
        {
          id: "s-term-2",
          title: "另一会话",
          createdAtMs: 500,
          updatedAtMs: 1000,
          isActive: false,
        },
      ],
      initialTerminals: [
        {
          terminalId: "term-global-1",
          shellKind: "pwsh",
          cwd: "C:\\repo\\dev-work",
          cwdTrust: "verified",
          cols: 80,
          rows: 24,
          commandState: { kind: "running", commandId: "cmd-1", startedAtMs: 1 },
          alternateScreen: false,
          awaitingInput: false,
        },
      ],
    });
    render(<App />);
    await screen.findByRole("button", { name: "终端联动会话" });

    // 默认路径展示右栏开关，但冷启动右栏收起、未主动调用 terminal_create 且零 localStorage 写入。
    const toggleBtn = screen.getByRole("button", { name: "展开右侧面板" });
    expect(toggleBtn).toBeVisible();
    expect(document.querySelector("[data-right-pane]")).toBeNull();
    expect(window.localStorage.length).toBe(0);
    expect(harness.invoke.mock.calls.filter(([cmd]) => cmd === "terminal_create")).toHaveLength(0);

    // 运行中的全局用户终端点亮顶栏 6px 呼吸点。
    expect(await within(toggleBtn).findByLabelText("右侧面板有活跃任务")).toBeVisible();

    // 按 Ctrl+J 展开右栏：直接展示已有的全局用户终端而不重复自动创建。
    act(() => {
      window.dispatchEvent(new KeyboardEvent("keydown", { key: "j", ctrlKey: true, bubbles: true }));
    });
    const pane = await screen.findByRole("complementary", { name: "右侧工作面板" });
    expect(pane).toBeVisible();
    expect(within(pane).getByRole("tab", { name: /dev-work/ })).toBeVisible();
    expect(harness.invoke.mock.calls.filter(([cmd]) => cmd === "terminal_create")).toHaveLength(0);

    // 切到另一会话：全局用户终端与顶栏呼吸点保持可见，不被会话切换隐藏。
    await user.click(screen.getByRole("button", { name: "另一会话" }));
    await waitFor(() => {
      expect(within(pane).getByRole("tab", { name: /dev-work/ })).toBeVisible();
      expect(within(toggleBtn).getByLabelText("右侧面板有活跃任务")).toBeVisible();
    });
  });

  it("浏览器预览态展开右栏展示终端空态且零 IPC 调用", async () => {
    const user = userEvent.setup();
    setWindowWidth(1280);
    render(<App />);

    await user.click(screen.getByRole("button", { name: "展开右侧面板" }));
    const pane = await screen.findByRole("complementary", { name: "右侧工作面板" });
    expect(within(pane).getByText("内置终端仅在桌面应用中可用")).toBeVisible();
    expect(within(pane).getByRole("button", { name: "新建终端" })).toBeDisabled();
  });

  it("桌面空视角首次展开自动创建 1 次 User 终端，手动关闭唯一标签停留引导空态且不自动重建", async () => {
    const user = userEvent.setup();
    setWindowWidth(1400);
    const harness = setupDesktopMock({
      platform: "windows",
      apiKeyConfigured: true,
      initialSessions: [
        {
          id: "s-auto-term",
          title: "自动创建终端会话",
          workspaceRoot: "C:\\Users\\demo\\auto-repo",
          createdAtMs: 1000,
          updatedAtMs: 2000,
          isActive: false,
        },
      ],
    });
    render(<App />);
    await screen.findByRole("button", { name: "自动创建终端会话" });

    // 冷启动右栏收起：零 terminal_create。
    expect(harness.invoke.mock.calls.filter(([cmd]) => cmd === "terminal_create")).toHaveLength(0);

    // 首次展开右栏：空视角自动触发 1 次 terminal_create；cwd 与工作区一致时标签去冗余显示 shell 简名，不再渲染冗余底栏。
    await user.click(screen.getByRole("button", { name: "展开右侧面板" }));
    const pane = await screen.findByRole("complementary", { name: "右侧工作面板" });
    const autoTab = await within(pane).findByRole("tab", { name: /pwsh/ });
    expect(autoTab).toBeVisible();
    expect(autoTab).toHaveAttribute("title", expect.stringContaining("auto-repo"));
    expect(pane.querySelector("[data-terminal-footer]")).toBeNull();

    const createCalls = harness.invoke.mock.calls.filter(([cmd]) => cmd === "terminal_create");
    expect(createCalls).toHaveLength(1);
    expect(createCalls[0]?.[1]).toEqual({
      input: { cwd: "C:\\Users\\demo\\auto-repo" },
    });

    // 手动关闭唯一终端标签：停留在「暂无打开的终端」引导空态，绝不自动重建。
    await user.click(within(pane).getByRole("button", { name: "关闭终端 pwsh" }));
    expect(await within(pane).findByText("暂无打开的终端")).toBeVisible();
    expect(harness.invoke.mock.calls.filter(([cmd]) => cmd === "terminal_create")).toHaveLength(1);

    // 视口完成有效度量后再次新建终端，应附带估算后的初始 cols/rows 减少起壳尺寸跳变。
    const viewport = pane.querySelector("[data-right-pane-viewport]");
    expect(viewport).not.toBeNull();
    if (viewport) {
      vi.spyOn(viewport, "getBoundingClientRect").mockReturnValue({
        x: 0,
        y: 0,
        width: 640,
        height: 600,
        top: 0,
        left: 0,
        right: 640,
        bottom: 600,
        toJSON: () => ({}),
      });
      fireEvent(window, new Event("resize"));
    }
    const firstCreateButton = within(pane).getAllByRole("button", { name: "新建终端" })[0];
    expect(firstCreateButton).toBeDefined();
    if (!firstCreateButton) return;
    await user.click(firstCreateButton);
    await waitFor(() => {
      expect(harness.invoke.mock.calls.filter(([cmd]) => cmd === "terminal_create")).toHaveLength(2);
    });
    const secondCreate = harness.invoke.mock.calls.filter(([cmd]) => cmd === "terminal_create")[1];
    expect(secondCreate?.[1]).toEqual({
      input: {
        cwd: "C:\\Users\\demo\\auto-repo",
        cols: 78,
        rows: 29,
      },
    });
  });

  it("支持 Ctrl/Cmd+J 开关、1320px 双向互斥、底停靠与左栏并存及设置页往返保活", async () => {
    const user = userEvent.setup();
    setWindowWidth(1400);
    setWindowHeight(860);
    window.history.replaceState(null, "", "/?rightPanePreview=1");
    setupDesktopMock({ platform: "windows", apiKeyConfigured: true });
    render(<App />);
    await screen.findByRole("heading", { level: 1, name: "开始新对话" });

    // 冷启动默认收起，宽屏（>= 1320px）按 Ctrl+J 展开并保留左栏（三栏并存）。
    expect(screen.queryByRole("complementary", { name: "右侧工作面板" })).toBeNull();
    act(() => {
      window.dispatchEvent(new KeyboardEvent("keydown", { key: "j", ctrlKey: true, bubbles: true }));
    });
    const pane = await screen.findByRole("complementary", { name: "右侧工作面板" });
    expect(pane).toBeVisible();
    expect(screen.getByRole("navigation", { name: "侧栏" })).toBeVisible();

    // 在右栏输入内容后切入设置页：保活容器须显式挂 hidden + inert，设置页内 Ctrl+J 不误触发，返回对话后状态完整保留。
    const previewInput = await screen.findByLabelText("终端保活校验输入");
    await user.type(previewInput, "保持终端会话状态");
    await user.click(screen.getByRole("button", { name: "设置" }));
    await screen.findByRole("navigation", { name: "设置导航" });
    const chatContainer = document.querySelector("[data-workbench-chat]");
    expect(chatContainer).toHaveAttribute("hidden");
    expect(chatContainer).toHaveAttribute("inert");
    expect(screen.queryByRole("complementary", { name: "右侧工作面板" })).toBeNull();

    act(() => {
      window.dispatchEvent(new KeyboardEvent("keydown", { key: "j", ctrlKey: true, bubbles: true }));
    });
    await user.click(screen.getByRole("button", { name: "返回对话" }));
    expect(screen.getByRole("complementary", { name: "右侧工作面板" })).toBeVisible();
    expect(screen.getByLabelText("终端保活校验输入")).toHaveValue("保持终端会话状态");

    // 规则 ②：右停靠已展开时窗口缩窄跨过 1320px（1280px）自动收折左栏，拉宽回 >= 1320px 自动恢复左栏。
    act(() => {
      setWindowWidth(1280);
      window.dispatchEvent(new Event("resize"));
    });
    expect(screen.queryByRole("navigation", { name: "侧栏" })).toBeNull();
    expect(screen.getByRole("complementary", { name: "右侧工作面板" })).toBeVisible();

    act(() => {
      setWindowWidth(1400);
      window.dispatchEvent(new Event("resize"));
    });
    expect(screen.getByRole("navigation", { name: "侧栏" })).toBeVisible();
    expect(screen.getByRole("complementary", { name: "右侧工作面板" })).toBeVisible();

    // 再次缩窄跨过 1320px，切至底部停靠后自动恢复此前被动收折的左栏，二者和平并存。
    act(() => {
      setWindowWidth(1280);
      window.dispatchEvent(new Event("resize"));
    });
    expect(screen.queryByRole("navigation", { name: "侧栏" })).toBeNull();

    await user.click(screen.getByRole("button", { name: "停靠到底部" }));
    expect(screen.getByRole("complementary", { name: "底部工作面板" })).toBeVisible();
    expect(screen.getByRole("navigation", { name: "侧栏" })).toBeVisible();
    expect(screen.getByLabelText("终端保活校验输入")).toHaveValue("保持终端会话状态");

    // 在 1280px 下从底停靠切回右停靠：自动收折左栏。
    await user.click(screen.getByRole("button", { name: "停靠到右侧" }));
    expect(screen.queryByRole("navigation", { name: "侧栏" })).toBeNull();
    expect(screen.getByRole("complementary", { name: "右侧工作面板" })).toBeVisible();

    // 规则 ③：窄屏且右停靠展开态下点击「展开侧栏」自动互斥收起右栏。
    await user.click(screen.getByRole("button", { name: "展开侧栏" }));
    expect(screen.getByRole("navigation", { name: "侧栏" })).toBeVisible();
    expect(screen.queryByRole("complementary", { name: "右侧工作面板" })).toBeNull();

    // 规则 ①：窄屏下手动展开右栏自动收折左栏，收起右栏后被动收折的左栏自动恢复。
    await user.click(screen.getByRole("button", { name: "展开右侧面板" }));
    expect(screen.queryByRole("navigation", { name: "侧栏" })).toBeNull();
    expect(screen.getByRole("complementary", { name: "右侧工作面板" })).toBeVisible();
    expect(screen.getByLabelText("终端保活校验输入")).toHaveValue("保持终端会话状态");

    await user.click(screen.getByRole("button", { name: "收起右侧面板" }));
    expect(screen.queryByRole("complementary", { name: "右侧工作面板" })).toBeNull();
    expect(screen.getByRole("navigation", { name: "侧栏" })).toBeVisible();

    // 用户先手动收起左栏后，再在窄屏展开/收起右栏、切底停靠或拉宽至 1400px，均不得误覆盖手动收折态。
    await user.click(screen.getByRole("button", { name: "收起侧栏" }));
    expect(screen.queryByRole("navigation", { name: "侧栏" })).toBeNull();
    await user.click(screen.getByRole("button", { name: "展开右侧面板" }));
    await user.click(screen.getByRole("button", { name: "停靠到底部" }));
    expect(screen.queryByRole("navigation", { name: "侧栏" })).toBeNull();
    await user.click(screen.getByRole("button", { name: "停靠到右侧" }));
    act(() => {
      setWindowWidth(1400);
      window.dispatchEvent(new Event("resize"));
    });
    expect(screen.queryByRole("navigation", { name: "侧栏" })).toBeNull();
    await user.click(screen.getByRole("button", { name: "收起右侧面板" }));
    expect(screen.queryByRole("navigation", { name: "侧栏" })).toBeNull();
  });

  it("底部停靠方位与高度拖拽/双击复位持久化并在重挂后完整恢复", async () => {
    const user = userEvent.setup();
    setWindowWidth(1400);
    setWindowHeight(860);
    window.history.replaceState(null, "", "/?rightPanePreview=1");
    setupDesktopMock({ platform: "windows", apiKeyConfigured: true });
    const { unmount } = render(<App />);
    await screen.findByRole("heading", { level: 1, name: "开始新对话" });

    await user.click(screen.getByRole("button", { name: "展开右侧面板" }));
    await user.click(screen.getByRole("button", { name: "停靠到底部" }));
    expect(window.localStorage.getItem("zach-agent:right-pane-dock")).toBe("bottom");

    const hSep = await screen.findByRole("separator", { name: "调整底部面板高度" });
    expect(hSep).toHaveAttribute("aria-valuenow", "260");

    fireEvent.pointerDown(hSep, { button: 0, clientY: 500, pointerId: 1 });
    fireEvent.pointerMove(window, { clientY: 440 });
    fireEvent.pointerUp(window);
    expect(window.localStorage.getItem("zach-agent:right-pane-height")).toBe("320");
    expect(hSep).toHaveAttribute("aria-valuenow", "320");

    // 卸载重挂后仍恢复为底部停靠及 320px 偏好高，双击分隔手柄复位至 260px。
    unmount();
    render(<App />);
    await screen.findByRole("heading", { level: 1, name: "开始新对话" });
    await user.click(screen.getByRole("button", { name: "展开底部面板" }));
    const restoredSep = await screen.findByRole("separator", { name: "调整底部面板高度" });
    expect(restoredSep).toHaveAttribute("aria-valuenow", "320");

    await user.dblClick(restoredSep);
    expect(window.localStorage.getItem("zach-agent:right-pane-height")).toBe("260");
    expect(restoredSep).toHaveAttribute("aria-valuenow", "260");
  });

  it("窄屏钳位态单击或取消拖拽分隔线不覆写已保存偏好宽，宽屏恢复原宽", async () => {
    setWindowWidth(1400);
    window.history.replaceState(null, "", "/?rightPanePreview=1");
    setupDesktopMock({ platform: "windows", apiKeyConfigured: true });
    render(<App />);
    await screen.findByRole("heading", { level: 1, name: "开始新对话" });

    act(() => {
      window.dispatchEvent(new KeyboardEvent("keydown", { key: "j", ctrlKey: true, bubbles: true }));
    });
    const separator = await screen.findByRole("separator", { name: "调整右侧面板宽度" });

    // 在 1400px（默认 480px）拖拽加宽 100px 至 580px 并持久化。
    fireEvent.pointerDown(separator, { button: 0, clientX: 800, pointerId: 1 });
    fireEvent.pointerMove(window, { clientX: 700 });
    fireEvent.pointerUp(window);
    expect(window.localStorage.getItem("zach-agent:right-pane-width")).toBe("580");
    expect(separator).toHaveAttribute("aria-valuenow", "580");

    // 缩窄至 900px（左栏互斥收起，S = 888，动态钳位至 460px），零位移单击及拖拽取消均不得覆写 580px 偏好宽。
    act(() => {
      setWindowWidth(900);
      window.dispatchEvent(new Event("resize"));
    });
    expect(separator).toHaveAttribute("aria-valuenow", "460");

    fireEvent.pointerDown(separator, { button: 0, clientX: 660, pointerId: 2 });
    fireEvent.pointerUp(window);
    expect(window.localStorage.getItem("zach-agent:right-pane-width")).toBe("580");

    fireEvent.pointerDown(separator, { button: 0, clientX: 660, pointerId: 3 });
    fireEvent.pointerMove(window, { clientX: 700 });
    fireEvent.pointerCancel(window);
    expect(window.localStorage.getItem("zach-agent:right-pane-width")).toBe("580");

    // 拉宽回 1400px 后完整恢复 580px。
    act(() => {
      setWindowWidth(1400);
      window.dispatchEvent(new Event("resize"));
    });
    expect(separator).toHaveAttribute("aria-valuenow", "580");
  });

  it("键盘从已展开工作区浮层进入设置页时自动收敛浮层，不吞掉设置弹窗的 Escape", async () => {
    const user = userEvent.setup();
    setWindowWidth(1280);
    setupDesktopMock({ platform: "windows", apiKeyConfigured: true });
    render(<App />);
    await screen.findByRole("heading", { level: 1, name: "开始新对话" });

    // 打开工作区浮层后，直接用键盘在侧栏「设置」按 Enter（不触发外部 pointerdown）。
    await user.click(screen.getByRole("button", { name: "绑定会话工作区" }));
    expect(screen.getByRole("dialog", { name: "会话工作区" })).toBeVisible();
    const settingsBtn = screen.getByRole("button", { name: "设置" });
    settingsBtn.focus();
    await user.keyboard("{Enter}");

    // 进入设置页“模型广场”打开「添加服务商」模态框，一次 Escape 必须立刻关闭弹窗。
    await user.click(await screen.findByRole("tab", { name: "模型广场" }));
    await user.click(screen.getByRole("button", { name: "添加服务商" }));
    expect(screen.getByRole("dialog", { name: "添加服务商" })).toBeVisible();
    await user.keyboard("{Escape}");
    expect(screen.queryByRole("dialog", { name: "添加服务商" })).toBeNull();

    // 返回对话页，原工作区浮层已收敛关闭不残留。
    await user.click(screen.getByRole("button", { name: "返回对话" }));
    expect(screen.queryByRole("dialog", { name: "会话工作区" })).toBeNull();
  });

  it("回退确认模态框开启时按 Ctrl+J 不误展开右栏", async () => {
    const user = userEvent.setup();
    const t1 = new Date(2026, 11, 11, 10, 0, 0).getTime();
    setWindowWidth(1280);
    window.history.replaceState(null, "", "/?rightPanePreview=1");
    setupDesktopMock({
      platform: "windows",
      apiKeyConfigured: true,
      initialSessions: [
        {
          id: "s-modal",
          title: "弹窗阻断会话",
          model: "claude-sonnet-4-5",
          createdAtMs: t1,
          updatedAtMs: t1,
          isActive: false,
        },
      ],
      initialMessages: {
        "s-modal": [
          { id: "s-modal:msg:0", role: "user", content: "测试问题", createdAtMs: t1 },
          { id: "s-modal:msg:1", role: "assistant", content: "测试回答", createdAtMs: t1 + 100, status: "completed" },
        ],
      },
    });
    render(<App />);
    await screen.findByText("测试回答");

    await user.click(screen.getByRole("button", { name: "回退到此消息" }));
    expect(await screen.findByRole("dialog", { name: "回退到此消息" })).toBeVisible();

    act(() => {
      window.dispatchEvent(new KeyboardEvent("keydown", { key: "j", ctrlKey: true, bubbles: true }));
    });
    expect(screen.queryByRole("complementary", { name: "右侧工作面板" })).toBeNull();

    await user.click(screen.getByRole("button", { name: "取消" }));
    act(() => {
      window.dispatchEvent(new KeyboardEvent("keydown", { key: "j", ctrlKey: true, bubbles: true }));
    });
    expect(await screen.findByRole("complementary", { name: "右侧工作面板" })).toBeVisible();
  });

  it("在设置页切换深浅外观时同步更新原生窗口与 WebView 画布底色，右栏收起期间缩放再展开仍准确按当前窗宽互斥", async () => {
    const user = userEvent.setup();
    setWindowWidth(1280);
    window.history.replaceState(null, "", "/?rightPanePreview=1");
    const harness = setupDesktopMock({ platform: "windows", apiKeyConfigured: true });
    render(<App />);
    await screen.findByRole("heading", { level: 1, name: "开始新对话" });

    // 右栏收起时窗口缩窄至 960px 再展开右栏，应即时读取最新窗宽并触发 < 1320px 左栏互斥收折。
    act(() => {
      setWindowWidth(960);
      window.dispatchEvent(new Event("resize"));
    });
    await user.click(screen.getByRole("button", { name: "展开右侧面板" }));
    expect(screen.queryByRole("navigation", { name: "侧栏" })).toBeNull();
    expect(screen.getByRole("complementary", { name: "右侧工作面板" })).toBeVisible();

    // 切入设置页并切换深色主题，同步原生窗口与 WebView 外壳底座底色为 #101216。
    await user.click(screen.getByRole("button", { name: "展开侧栏" }));
    await user.click(screen.getByRole("button", { name: "设置" }));
    await user.click(await screen.findByRole("radio", { name: /深色/ }));

    await waitFor(() => {
      const windowBg = harness.invoke.mock.calls.filter(
        ([cmd]) => cmd === "plugin:window|set_background_color",
      );
      const webviewBg = harness.invoke.mock.calls.filter(
        ([cmd]) => cmd === "plugin:webview|set_webview_background_color",
      );
      expect(windowBg.at(-1)?.[1]).toEqual({ label: "main", value: "#101216" });
      expect(webviewBg.at(-1)?.[1]).toEqual({ label: "main", value: "#101216" });
    });
  });

  it("useRightPane 收起期间窗口连续 resize 零额外重渲染，经 toggle 与 openModule 展开均按最新窗宽钳位", () => {
    setWindowWidth(1400);
    let renderCount = 0;
    let collapsed = false;
    const latest: { current: RightPaneController | null } = { current: null };
    const setSidebarCollapsed = vi.fn((next: boolean) => {
      collapsed = next;
    });

    function Probe({ sidebarCollapsed }: { sidebarCollapsed: boolean }) {
      renderCount += 1;
      latest.current = useRightPane({
        view: "chat",
        platform: "windows",
        moduleIds: ["terminal"],
        sidebarCollapsed,
        setSidebarCollapsed,
      });
      return null;
    }

    const { rerender } = render(<Probe sidebarCollapsed={collapsed} />);
    const rendersBeforeResize = renderCount;

    // 收起态下连续大幅缩放窗口至 880px，不得触发任何顶层重渲染。
    act(() => {
      for (const width of [1280, 1120, 960, 880]) {
        setWindowWidth(width);
        window.dispatchEvent(new Event("resize"));
      }
    });
    expect(renderCount).toBe(rendersBeforeResize);

    // 在 880px 下经 toggle 展开：自动互斥收折左栏，S = 868，钳位至 440px（868 - 420 - 8）。
    act(() => {
      latest.current?.toggle();
    });
    expect(setSidebarCollapsed).toHaveBeenCalledWith(true);
    rerender(<Probe sidebarCollapsed={collapsed} />);
    expect(latest.current?.open).toBe(true);
    expect(latest.current?.renderedSize).toBe(440);

    // 宽屏写入 560px 偏好宽后收起，在收起态缩窄至 900px（仍零重渲染），再经 openModule 展开立即钳位至 460px。
    act(() => {
      setWindowWidth(1400);
      window.dispatchEvent(new Event("resize"));
    });
    act(() => {
      latest.current?.commitSize(560);
      latest.current?.close();
    });
    collapsed = false;
    setSidebarCollapsed.mockClear();
    rerender(<Probe sidebarCollapsed={collapsed} />);
    const rendersWhileClosed = renderCount;

    act(() => {
      setWindowWidth(900);
      window.dispatchEvent(new Event("resize"));
    });
    expect(renderCount).toBe(rendersWhileClosed);

    act(() => {
      latest.current?.openModule("terminal");
    });
    expect(setSidebarCollapsed).toHaveBeenCalledWith(true);
    rerender(<Probe sidebarCollapsed={collapsed} />);
    expect(latest.current?.open).toBe(true);
    expect(latest.current?.renderedSize).toBe(460);
  });
});
