import { act, render, screen, waitFor, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { afterEach, describe, expect, it } from "vitest";

import type { TokenUsageDto } from "@/types/ipc-chat";

import { App } from "./App";
import {
  resetDesktopTestEnv,
  setupDesktopMock,
  submitText,
} from "./tests/desktop-harness.test.helper";

afterEach(() => {
  resetDesktopTestEnv();
});

describe("App 桌面工作台：会话冷启动、切换竞态与生命周期", () => {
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
          approvalMode: "auto_edit",
          createdAtMs: now - 1000,
          updatedAtMs: now,
          isActive: false,
        },
        {
          id: "s-yesterday",
          title: "昨天的重构方案",
          model: "claude-sonnet-4-5",
          approvalMode: "auto_edit",
          createdAtMs: yesterday,
          updatedAtMs: yesterday,
          isActive: false,
        },
        {
          id: "s-earlier",
          title: "更早的设计评审",
          approvalMode: "auto_edit",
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
    await userEvent.setup({ delay: null }).click(screen.getByRole("button", { name: "昨天的重构方案" }));
    await userEvent.setup({ delay: null }).click(screen.getByRole("button", { name: "更早的设计评审" }));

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
    await userEvent.setup({ delay: null }).click(screen.getByRole("button", { name: "重命名会话：更早的设计评审" }));
    const renameInput = screen.getByLabelText("编辑会话标题");
    await userEvent.setup({ delay: null }).clear(renameInput);
    await userEvent.setup({ delay: null }).type(renameInput, "   {enter}");

    const sidebar = screen.getByRole("navigation", { name: "侧栏" });
    const sidebarAlert = await within(sidebar).findByRole("alert");
    expect(sidebarAlert).toHaveTextContent("会话标题不能为空");

    await userEvent.setup({ delay: null }).clear(renameInput);
    await userEvent.setup({ delay: null }).type(renameInput, "最终架构定稿{enter}");
    await waitFor(() => {
      expect(screen.getByRole("banner")).toHaveTextContent("最终架构定稿");
    });
    expect(within(sidebar).queryByRole("alert")).not.toBeInTheDocument();

    // 删除当前选中会话：行内确认后从列表移除并回到空白新会话态。
    await userEvent.setup({ delay: null }).click(screen.getByRole("button", { name: "删除会话：最终架构定稿" }));
    await userEvent.setup({ delay: null }).click(screen.getByRole("button", { name: "确认删除" }));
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
        { id: "s-cache", title: "缓存会话", approvalMode: "auto_edit", createdAtMs: now - 10, updatedAtMs: now, isActive: false },
        { id: "s-plain", title: "无缓存会话", approvalMode: "auto_edit", createdAtMs: now - 20, updatedAtMs: now - 20, isActive: false },
        { id: "s-text", title: "纯文本会话", approvalMode: "auto_edit", createdAtMs: now - 30, updatedAtMs: now - 30, isActive: false },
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
    await userEvent.setup({ delay: null }).click(screen.getByRole("button", { name: "无缓存会话" }));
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
    await userEvent.setup({ delay: null }).click(screen.getByRole("button", { name: "纯文本会话" }));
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
          approvalMode: "auto_edit",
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
    await userEvent.setup({ delay: null }).click(screen.getByRole("button", { name: "新建会话" }));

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
          approvalMode: "auto_edit",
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
    await userEvent.setup({ delay: null }).click(screen.getByRole("button", { name: "删除会话：冷启动抢先提问" }));
    await userEvent.setup({ delay: null }).click(screen.getByRole("button", { name: "确认删除" }));
    await userEvent.setup({ delay: null }).click(screen.getByRole("button", { name: "删除会话：历史会话一" }));
    await userEvent.setup({ delay: null }).click(screen.getByRole("button", { name: "确认删除" }));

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
          approvalMode: "auto_edit",
          createdAtMs: now - 2000,
          updatedAtMs: now - 1000,
          isActive: false,
        },
        {
          id: "s-2",
          title: "会话二",
          approvalMode: "auto_edit",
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
    await userEvent.setup({ delay: null }).click(screen.getByRole("button", { name: "会话二" }));
    expect(await screen.findByText("会话二回复")).toBeInTheDocument();

    harness.deferDetailFor = new Set(["s-1"]);
    await userEvent.setup({ delay: null }).click(screen.getByRole("button", { name: "会话一" }));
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

  it("list_sessions、get_session_detail（冷启动与切换）与 delete_session 拒绝时退出 loading 并在侧栏展示报错", async () => {
    const user = userEvent.setup({ delay: null });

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
        { id: "s-1", title: "会话一", approvalMode: "auto_edit", createdAtMs: 2000, updatedAtMs: 2000, isActive: false },
        { id: "s-2", title: "会话二", approvalMode: "auto_edit", createdAtMs: 1000, updatedAtMs: 1000, isActive: false },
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
});
