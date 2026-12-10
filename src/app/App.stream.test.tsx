import { act, render, screen, waitFor, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { afterEach, describe, expect, it, vi } from "vitest";

import { StepTimeline } from "@/features/chat/timeline/StepTimeline";
import type * as StepTimelineModule from "@/features/chat/timeline/StepTimeline";
import type { SessionSummaryDto } from "@/types/ipc-chat";

import { App } from "./App";
import {
  makeDefaultStatus,
  resetDesktopTestEnv,
  setupDesktopMock,
  submitText,
} from "./tests/desktop-harness.test.helper";

vi.mock("@/features/chat/timeline/StepTimeline", async (importOriginal) => {
  const actual = await importOriginal<typeof StepTimelineModule>();
  return {
    ...actual,
    StepTimeline: vi.fn(actual.StepTimeline),
  };
});

afterEach(() => {
  resetDesktopTestEnv();
});

describe("App 桌面工作台：流式对话、步骤时间轴与进度投影", () => {
  it("流式多轮对话、切设置返回保留转录、停止取消，以及新建会话保留后台流隔离且左栏显示呼吸点", async () => {
    const harness = setupDesktopMock({ platform: "windows", apiKeyConfigured: true });
    render(<App />);

    await screen.findByRole("heading", { level: 1, name: "开始新对话" });
    const textarea = screen.getByLabelText("输入消息");
    await submitText(textarea, "第一轮提问");

    await waitFor(() => {
      expect(harness.sendInputs).toEqual([{ sessionId: null, content: "第一轮提问" }]);
    });
    expect(screen.getByRole("button", { name: "停止生成" })).toBeInTheDocument();

    harness.emit("run-1", {
      sessionId: "sess-1",
      runId: "run-1",
      seq: 0,
      type: "text_delta",
      stepIndex: 0,
      blockIndex: 0,
      delta: "第一段回复\n\n第二段",
    });

    // 切到独立设置视图期间流继续抵达，返回后完整保留对话与流式结果。
    await userEvent.click(screen.getByRole("button", { name: "设置" }));
    expect(await screen.findByRole("heading", { level: 1, name: "通用" })).toBeInTheDocument();
    expect(screen.queryByRole("navigation", { name: "侧栏" })).not.toBeInTheDocument();

    harness.emit("run-1", {
      sessionId: "sess-1",
      runId: "run-1",
      seq: 1,
      type: "text_delta",
      stepIndex: 0,
      blockIndex: 0,
      delta: "补充完成",
    });
    harness.emit("run-1", {
      sessionId: "sess-1",
      runId: "run-1",
      seq: 2,
      type: "run_finished",
      outcome: "completed",
      usage: { inputTokens: 12, outputTokens: 20 },
      finishedAtMs: 1_733_100_001_000,
    });

    await userEvent.click(screen.getByRole("button", { name: "返回对话" }));
    const transcript = screen.getByLabelText("对话记录");
    expect(within(transcript).getByText("第一轮提问")).toBeInTheDocument();
    expect(within(transcript).getByText("第一段回复")).toBeInTheDocument();
    expect(within(transcript).getByText("第二段补充完成")).toBeInTheDocument();

    const assistant = document.querySelector("[data-message-role='assistant']");
    expect(assistant).not.toBeNull();
    expect(assistant?.className).not.toMatch(/bg-surface-subtle|border|shadow/);

    // 第 2 轮携带 sessionId，并支持 Escape 触发 cancelRun 收敛。
    await submitText(screen.getByLabelText("输入消息"), "第二轮继续");
    await waitFor(() => {
      expect(harness.sendInputs[1]).toEqual({ sessionId: "sess-1", content: "第二轮继续" });
    });

    await userEvent.keyboard("{Escape}");
    expect(harness.cancelInputs).toEqual([{ sessionId: "sess-1", runId: "run-2" }]);

    harness.emit("run-2", {
      sessionId: "sess-1",
      runId: "run-2",
      seq: 0,
      type: "run_finished",
      outcome: "cancelled",
      usage: { inputTokens: 5, outputTokens: 1 },
      finishedAtMs: 1_733_100_002_000,
    });
    expect(await screen.findByText("已停止生成")).toBeInTheDocument();

    // T-018 多会话独立运行态：第 3 轮流式进行中点击“新建会话”，不强制中断旧流，
    // 旧会话在左栏持续显示 6px 呼吸点并禁用删除，增量严格隔离不泄露至新会话。
    await submitText(screen.getByLabelText("输入消息"), "第三轮流式");
    await waitFor(() => {
      expect(harness.sendInputs[2]).toEqual({ sessionId: "sess-1", content: "第三轮流式" });
    });
    await userEvent.click(screen.getByRole("button", { name: "新建会话" }));

    expect(harness.cancelInputs).toHaveLength(1);
    expect(screen.getByRole("heading", { level: 1, name: "开始新对话" })).toBeInTheDocument();

    const bgRow = document.querySelector("[data-session-id='sess-1']") as HTMLElement;
    expect(within(bgRow).getByLabelText("正在生成")).toBeInTheDocument();
    expect(within(bgRow).getByRole("button", { name: "删除会话：第一轮提问" })).toBeDisabled();

    // 后台会话继续产出增量，绝不泄露到空白新会话中。
    harness.emit("run-3", {
      sessionId: "sess-1",
      runId: "run-3",
      seq: 0,
      type: "text_delta",
      stepIndex: 0,
      blockIndex: 0,
      delta: "后台持续生成的内容",
    });
    expect(screen.queryByText("后台持续生成的内容")).not.toBeInTheDocument();

    // 可并发在新会话中发起独立对话，互不串流。
    await submitText(screen.getByLabelText("输入消息"), "第二个独立会话");
    await waitFor(() => {
      expect(harness.sendInputs[3]).toEqual({ sessionId: null, content: "第二个独立会话" });
    });
    harness.emit("run-4", {
      sessionId: "sess-2",
      runId: "run-4",
      seq: 0,
      type: "text_delta",
      stepIndex: 0,
      blockIndex: 0,
      delta: "会话二的独立回复",
    });
    expect(screen.getByText("会话二的独立回复")).toBeInTheDocument();
    expect(screen.queryByText("后台持续生成的内容")).not.toBeInTheDocument();

    // 切回 sess-1 立即看到后台累积的实时流内容，且收尾后呼吸点消失。
    await userEvent.click(within(bgRow).getByRole("button", { name: /^第一轮提问/ }));
    expect(screen.getByText("后台持续生成的内容")).toBeInTheDocument();
    expect(screen.getByRole("button", { name: "停止生成" })).toBeInTheDocument();

    harness.emit("run-3", {
      sessionId: "sess-1",
      runId: "run-3",
      seq: 1,
      type: "run_finished",
      outcome: "completed",
      usage: { inputTokens: 9, outputTokens: 10 },
      finishedAtMs: 1_733_100_003_000,
    });
    await waitFor(() => {
      expect(within(bgRow).queryByLabelText("正在生成")).not.toBeInTheDocument();
    });
    expect(within(bgRow).getByRole("button", { name: "删除会话：第一轮提问" })).not.toBeDisabled();
  });

  it("MISSING_API_KEY、RUN_ALREADY_ACTIVE 与 PROVIDER_ERROR 均在触发区附近内联展示 role=alert", async () => {
    const harness = setupDesktopMock({ platform: "windows", apiKeyConfigured: false });
    render(<App />);

    await screen.findByRole("heading", { level: 1, name: "尚未配置 API 密钥" });
    await submitText(screen.getByLabelText("输入消息"), "测试报错");

    const missingAlert = await screen.findByRole("alert");
    expect(missingAlert).toHaveTextContent("尚未配置 API 密钥");

    harness.setStatus(makeDefaultStatus("windows", true));
    harness.failNextSend = {
      code: "RUN_ALREADY_ACTIVE",
      message: "该会话已有正在运行的任务",
      retryable: false,
    };
    await userEvent.click(screen.getByRole("button", { name: "发送" }));
    expect(await screen.findByRole("alert")).toHaveTextContent("当前会话仍在生成中");

    await userEvent.click(screen.getByRole("button", { name: "发送" }));
    await waitFor(() => {
      expect(harness.channels.has("run-1")).toBe(true);
    });
    harness.emit("run-1", {
      sessionId: "sess-1",
      runId: "run-1",
      seq: 0,
      type: "run_finished",
      outcome: "failed",
      usage: { inputTokens: 0, outputTokens: 0 },
      finishedAtMs: 1_733_100_004_000,
      error: { code: "PROVIDER_ERROR", message: "上游返回 503", retryable: true },
    });

    expect(await screen.findByRole("alert")).toHaveTextContent("上游返回 503");
  });

  it("新会话 send_message 未决期间点击新建会话不会劫持界面，ack 到达后在后台运行", async () => {
    const harness = setupDesktopMock({ platform: "windows", apiKeyConfigured: true });
    render(<App />);

    await screen.findByRole("heading", { level: 1, name: "开始新对话" });
    harness.deferNextSend = true;

    await submitText(screen.getByLabelText("输入消息"), "未决新建会话测试");
    await waitFor(() => {
      expect(harness.sendInputs).toHaveLength(1);
    });

    await userEvent.click(screen.getByRole("button", { name: "新建会话" }));
    expect(harness.cancelInputs).toHaveLength(0);

    act(() => {
      harness.resolveDeferredSend?.();
    });

    const bgRow = await waitFor(() => {
      const el = document.querySelector("[data-session-id='sess-1']");
      expect(el).not.toBeNull();
      return el as HTMLElement;
    });
    expect(within(bgRow).getByLabelText("正在生成")).toBeInTheDocument();
    expect(screen.getByRole("heading", { level: 1, name: "开始新对话" })).toBeInTheDocument();
    expect(screen.queryByLabelText("对话记录")).not.toBeInTheDocument();
  });

  it("多轮对话续轮 send_message 未决期间按 Escape/停止，待 ack 返回后按真实 runId 取消，并支持 thinking_delta 与 max_steps_exceeded", async () => {
    const harness = setupDesktopMock({ platform: "windows", apiKeyConfigured: true });
    render(<App />);

    await screen.findByRole("heading", { level: 1, name: "开始新对话" });

    await submitText(screen.getByLabelText("输入消息"), "第一轮思考");
    await waitFor(() => {
      expect(harness.channels.has("run-1")).toBe(true);
    });
    harness.emit("run-1", {
      sessionId: "sess-1",
      runId: "run-1",
      seq: 0,
      type: "thinking_delta",
      stepIndex: 0,
      blockIndex: 0,
      delta: "内部推理",
    });
    expect(screen.getByRole("status")).toHaveTextContent("正在思考");

    harness.emit("run-1", {
      sessionId: "sess-1",
      runId: "run-1",
      seq: 1,
      type: "text_delta",
      stepIndex: 0,
      blockIndex: 1,
      delta: "正式回答",
    });
    expect(screen.getByRole("status")).toHaveTextContent("正在生成");

    harness.emit("run-1", {
      sessionId: "sess-1",
      runId: "run-1",
      seq: 2,
      type: "run_finished",
      outcome: "max_steps_exceeded",
      usage: { inputTokens: 8, outputTokens: 4 },
      finishedAtMs: 1_733_100_005_000,
    });
    expect(await screen.findByText("已达到单轮最大步数上限")).toBeInTheDocument();

    harness.deferNextSend = true;
    await submitText(screen.getByLabelText("输入消息"), "第二轮未决停止");
    await waitFor(() => {
      expect(harness.sendInputs).toHaveLength(2);
    });

    await userEvent.keyboard("{Escape}");
    expect(harness.cancelInputs).toHaveLength(0);

    act(() => {
      harness.resolveDeferredSend?.();
    });
    await waitFor(() => {
      expect(harness.cancelInputs).toEqual([{ sessionId: "sess-1", runId: "run-2" }]);
    });
  });

  it("后台会话收到 run_finished(failed) 与 run_finished(cancelled) 结束后切回仍保留错误提示与终态", async () => {
    const harness = setupDesktopMock({ platform: "windows", apiKeyConfigured: true });
    render(<App />);

    await screen.findByRole("heading", { level: 1, name: "开始新对话" });
    await submitText(screen.getByLabelText("输入消息"), "后台失败测试");
    await waitFor(() => {
      expect(harness.channels.has("run-1")).toBe(true);
    });

    // 切离会话 A，随后会话 A 在后台零正文落盘即以 PROVIDER_ERROR 失败。
    await userEvent.click(screen.getByRole("button", { name: "新建会话" }));
    harness.emit("run-1", {
      sessionId: "sess-1",
      runId: "run-1",
      seq: 0,
      type: "run_finished",
      outcome: "failed",
      usage: { inputTokens: 0, outputTokens: 0 },
      finishedAtMs: 1_733_100_004_000,
      error: { code: "PROVIDER_ERROR", message: "上游返回 503", retryable: true },
    });

    // 切回 sess-1（触发 get_session_detail）后仍必须保留 role="alert" 错误与“本次回复未完成”占位。
    const row = document.querySelector("[data-session-id='sess-1']") as HTMLElement;
    await userEvent.click(within(row).getByRole("button", { name: "后台失败测试" }));

    expect(await screen.findByRole("alert")).toHaveTextContent("上游返回 503");
    expect(screen.getByText("本次回复未完成")).toBeInTheDocument();

    // 再发第 2 轮并切走，后台部分输出后 cancelled，切回后 get_session_detail 的静态 completed 不得覆盖“已停止生成”。
    await submitText(screen.getByLabelText("输入消息"), "后台取消测试");
    await waitFor(() => {
      expect(harness.channels.has("run-2")).toBe(true);
    });
    await userEvent.click(screen.getByRole("button", { name: "新建会话" }));

    harness.emit("run-2", {
      sessionId: "sess-1",
      runId: "run-2",
      seq: 0,
      type: "text_delta",
      stepIndex: 0,
      blockIndex: 0,
      delta: "部分生成内容",
    });
    harness.emit("run-2", {
      sessionId: "sess-1",
      runId: "run-2",
      seq: 1,
      type: "run_finished",
      outcome: "cancelled",
      usage: { inputTokens: 4, outputTokens: 2 },
      finishedAtMs: 1_733_100_006_000,
    });

    await userEvent.click(within(row).getByRole("button", { name: "后台失败测试" }));
    expect(await screen.findByText("部分生成内容")).toBeInTheDocument();
    expect(await screen.findByText("已停止生成")).toBeInTheDocument();
  });

  it("实时归并步骤与工具流事件，正常完成后胶囊切为完成态汇总", async () => {
    const harness = setupDesktopMock({ platform: "windows", apiKeyConfigured: true });
    render(<App />);

    await screen.findByRole("heading", { level: 1, name: "开始新对话" });
    await submitText(screen.getByLabelText("输入消息"), "读一下 README");
    await waitFor(() => {
      expect(harness.channels.has("run-1")).toBe(true);
    });
    const base = { sessionId: "sess-1", runId: "run-1" };
    harness.emit("run-1", { ...base, seq: 0, type: "step_started", stepIndex: 0 });
    harness.emit("run-1", { ...base, seq: 1, type: "redacted_thinking", stepIndex: 0, blockIndex: 0 });
    harness.emit("run-1", {
      ...base,
      seq: 2,
      type: "tool_call_started",
      stepIndex: 0,
      toolUseId: "tu-1",
      toolName: "read_file",
      arguments: { path: "README.md", api_key: "[REDACTED]" },
    });
    expect(screen.getByRole("status")).toHaveTextContent("正在执行 read_file README.md");

    harness.emit("run-1", {
      ...base,
      seq: 3,
      type: "tool_call_finished",
      stepIndex: 0,
      toolUseId: "tu-1",
      toolName: "read_file",
      output: { content: [{ type: "text", text: "# 标题" }], isError: false },
      durationMs: 12,
    });
    harness.emit("run-1", {
      ...base,
      seq: 4,
      type: "step_finished",
      stepIndex: 0,
      durationMs: 1500,
      usage: { inputTokens: 100, outputTokens: 20 },
      stopReason: { kind: "tool_use" },
      model: "claude-sonnet-4-5",
    });
    harness.emit("run-1", { ...base, seq: 5, type: "step_started", stepIndex: 1 });
    harness.emit("run-1", { ...base, seq: 6, type: "text_delta", stepIndex: 1, blockIndex: 0, delta: "读取完成" });
    expect(screen.getByRole("status")).toHaveTextContent("正在生成");
    harness.emit("run-1", {
      ...base,
      seq: 7,
      type: "step_finished",
      stepIndex: 1,
      durationMs: 800,
      usage: { inputTokens: 150, outputTokens: 30 },
    });
    harness.emit("run-1", {
      ...base,
      seq: 8,
      type: "run_finished",
      outcome: "completed",
      usage: { inputTokens: 250, outputTokens: 50 },
      finishedAtMs: 1_733_100_007_000,
    });

    const capsule = await screen.findByRole("button", { name: "已完成 2 步 2.3s ↑250 ↓50" });
    expect(screen.queryByRole("status")).not.toBeInTheDocument();
    // T-036：正常完成后外层自动收折、纯正文收尾步铺在画布底部且不重复。
    expect(capsule).toHaveAttribute("aria-expanded", "false");
    expect(screen.getAllByText("读取完成")).toHaveLength(1);
    await userEvent.click(capsule);
    const list = screen.getByRole("list", { name: "执行步骤" });
    const step1Header = within(list).getByRole("button", { name: "第 1 步 claude-sonnet-4-5 1.5s ↑100 ↓20" });
    const step2Header = within(list).getByRole("button", { name: "第 2 步 800ms ↑150 ↓30" });
    // T-052：终态按步回溯视图点开外层后全部步骤默认展开，无需逐个点开。
    expect(step1Header).toHaveAttribute("aria-expanded", "true");
    expect(step2Header).toHaveAttribute("aria-expanded", "true");
    expect(
      Array.from(list.querySelectorAll<HTMLElement>("[data-timeline-row]")).map(
        (item) => item.dataset.timelineRow,
      ),
    ).toEqual(["reasoning", "tool", "model"]);
    expect(within(list).getByRole("button", { name: /推理 内容已加密/ })).toBeInTheDocument();
    expect(within(list).getByRole("button", { name: /read_file README\.md\s*12ms/ })).toBeInTheDocument();
    expect(screen.getAllByText("读取完成")).toHaveLength(1);
  });

  it("工具执行中取消：run_finished 统一闭合 running 步与工具，呼吸点立即停止且不需要 step_finished（异常终态保持展开）", async () => {
    const harness = setupDesktopMock({ platform: "windows", apiKeyConfigured: true });
    render(<App />);

    await screen.findByRole("heading", { level: 1, name: "开始新对话" });
    await submitText(screen.getByLabelText("输入消息"), "跑个慢命令");
    await waitFor(() => {
      expect(harness.channels.has("run-1")).toBe(true);
    });
    const base = { sessionId: "sess-1", runId: "run-1" };
    harness.emit("run-1", {
      ...base,
      seq: 0,
      type: "tool_call_started",
      stepIndex: 0,
      toolUseId: "tu-slow",
      toolName: "run_cmd",
      arguments: { cmd: "sleep 60" },
    });
    const transcript = screen.getByLabelText("对话记录");
    expect(transcript.querySelector(".animate-breathe")).not.toBeNull();

    await userEvent.click(screen.getByRole("button", { name: "停止生成" }));
    await waitFor(() => {
      expect(harness.cancelInputs).toEqual([{ sessionId: "sess-1", runId: "run-1" }]);
    });
    harness.emit("run-1", {
      ...base,
      seq: 1,
      type: "run_finished",
      outcome: "cancelled",
      usage: { inputTokens: 9, outputTokens: 1 },
      finishedAtMs: 1_733_100_008_000,
    });

    const capsule = await screen.findByRole("button", { name: "已停止 1 步 ↑9 ↓1" });
    // T-036：取消终态外层与异常步保持展开，工具行直接可见。
    expect(capsule).toHaveAttribute("aria-expanded", "true");
    expect(transcript.querySelector(".animate-breathe")).toBeNull();
    expect(screen.getByText("已停止生成")).toBeInTheDocument();
    const toolRow = screen.getByRole("button", { name: /run_cmd sleep 60/ });
    // 用户主动停止不是故障：被打断的工具行保持中性色，只有真正的报错行才切 text-danger。
    expect(toolRow.querySelector(".lucide-wrench")).toHaveClass("text-fg-secondary");
    expect(toolRow.querySelector(".lucide-wrench")).not.toHaveClass("text-danger");
    expect(toolRow.querySelector(".animate-breathe")).toBeNull();
    expect(screen.getByText("已中止", { selector: "p" })).toHaveClass("text-fg-secondary");
    expect(screen.getByLabelText("对话记录").querySelector("[data-step-timeline] .text-danger")).toBeNull();
  });

  it("工具执行中宿主报错：run_finished(failed) 把运行错误写进该工具行，失败原因在时间轴直接可见", async () => {
    const harness = setupDesktopMock({ platform: "windows", apiKeyConfigured: true });
    render(<App />);

    await screen.findByRole("heading", { level: 1, name: "开始新对话" });
    await submitText(screen.getByLabelText("输入消息"), "写入只读盘");
    await waitFor(() => {
      expect(harness.channels.has("run-1")).toBe(true);
    });
    const base = { sessionId: "sess-1", runId: "run-1" };
    harness.emit("run-1", {
      ...base,
      seq: 0,
      type: "tool_call_started",
      stepIndex: 0,
      toolUseId: "tu-w",
      toolName: "write_file",
      arguments: { path: "/ro/out.txt" },
    });
    harness.emit("run-1", {
      ...base,
      seq: 1,
      type: "run_finished",
      outcome: "failed",
      usage: { inputTokens: 3, outputTokens: 1 },
      finishedAtMs: 1_733_100_009_000,
      error: { code: "INTERNAL_ERROR", message: "磁盘只读", retryable: false },
    });

    // T-036：失败终态保持展开，报错工具行直接可见。
    const capsule = await screen.findByRole("button", { name: /未完成 1 步/ });
    expect(capsule).toHaveAttribute("aria-expanded", "true");
    const toolRow = screen.getByRole("button", { name: /write_file \/ro\/out\.txt/ });
    expect(toolRow.querySelector(".lucide-wrench")).toHaveClass("text-danger");
    const note = screen.getByText("磁盘只读", { selector: "p" });
    expect(note).toHaveClass("text-danger");
    await userEvent.click(toolRow);
    expect(screen.getByRole("region", { name: "write_file /ro/out.txt 的详情" })).toHaveTextContent("磁盘只读");
  });

  it("运行失败时把错误文案收口到仍在运行的步骤异常行（失败终态保持展开）", async () => {
    const harness = setupDesktopMock({ platform: "windows", apiKeyConfigured: true });
    render(<App />);

    await screen.findByRole("heading", { level: 1, name: "开始新对话" });
    await submitText(screen.getByLabelText("输入消息"), "触发上游错误");
    await waitFor(() => {
      expect(harness.channels.has("run-1")).toBe(true);
    });
    const base = { sessionId: "sess-1", runId: "run-1" };
    harness.emit("run-1", { ...base, seq: 0, type: "step_started", stepIndex: 0 });
    harness.emit("run-1", {
      ...base,
      seq: 1,
      type: "run_finished",
      outcome: "failed",
      usage: { inputTokens: 0, outputTokens: 0 },
      finishedAtMs: 1_733_100_010_000,
      error: { code: "PROVIDER_ERROR", message: "上游返回 503", retryable: true },
    });

    const capsule = await screen.findByRole("button", { name: /未完成 1 步/ });
    expect(capsule).toHaveAttribute("aria-expanded", "true");
    const list = screen.getByRole("list", { name: "执行步骤" });
    const abnormal = Array.from(list.querySelectorAll<HTMLElement>("[data-timeline-row]")).find(
      (item) => item.dataset.timelineRow === "abnormal",
    );
    expect(abnormal).toHaveTextContent("执行失败");
    expect(within(abnormal as HTMLElement).getByText("上游返回 503")).toHaveClass("text-danger");
    // 错误已由时间轴异常行唯一承接，不再在输入舱上方重复渲染红框或“本次回复未完成”。
    expect(screen.getAllByText(/上游返回 503/)).toHaveLength(1);
    expect(screen.getAllByRole("alert")).toHaveLength(1);
    expect(screen.queryByText("本次回复未完成")).toBeNull();
  });

  it("新会话 send_message 未决期间点击新建会话，新空白页可立即发送独立消息且按 Escape 不误取消旧请求", async () => {
    const harness = setupDesktopMock({ platform: "windows", apiKeyConfigured: true });
    render(<App />);

    await screen.findByRole("heading", { level: 1, name: "开始新对话" });
    harness.deferNextSend = true;

    await submitText(screen.getByLabelText("输入消息"), "第一个未决新会话");
    await waitFor(() => {
      expect(harness.sendInputs).toHaveLength(1);
    });
    expect(screen.getByRole("button", { name: "停止生成" })).toBeInTheDocument();

    // 点击“新建会话”切入全新空白页：不再显示停止按钮、按 Escape 不误伤旧请求、且可立即发起第二个新会话。
    await userEvent.click(screen.getByRole("button", { name: "新建会话" }));
    expect(screen.queryByRole("button", { name: "停止生成" })).not.toBeInTheDocument();
    expect(screen.getByRole("button", { name: "发送" })).toBeInTheDocument();

    await userEvent.keyboard("{Escape}");
    expect(harness.cancelInputs).toHaveLength(0);

    await submitText(screen.getByLabelText("输入消息"), "第二个并发新会话");
    await waitFor(() => {
      expect(harness.sendInputs).toHaveLength(2);
    });
    const transcript2 = await screen.findByLabelText("对话记录");
    expect(within(transcript2).getByText("第二个并发新会话")).toBeInTheDocument();

    // 释放第一个未决请求的 ack：静默入栏并显示呼吸点，不劫持当前 sess-2 也不触发误取消。
    act(() => {
      harness.resolveDeferredSend?.();
    });
    const firstRow = await waitFor(() => {
      const el = document.querySelector("[data-session-id='sess-1']");
      expect(el).not.toBeNull();
      return el as HTMLElement;
    });
    expect(within(firstRow).getByLabelText("正在生成")).toBeInTheDocument();
    expect(within(screen.getByLabelText("对话记录")).getByText("第二个并发新会话")).toBeInTheDocument();
    expect(harness.cancelInputs).toHaveLength(0);
  });

  it("后台会话收到的 tool_output_delta 静默归并不抢焦点，切回后可见；取消前同步刷新并在切回历史后显示已中止", async () => {
    const now = Date.now();
    const historySession: SessionSummaryDto = {
      id: "sess-other",
      title: "历史会话",
      model: "claude-sonnet-4-5",
      createdAtMs: now - 10_000,
      updatedAtMs: now - 5_000,
      isActive: false,
    };
    const harness = setupDesktopMock({
      platform: "windows",
      apiKeyConfigured: true,
      initialSessions: [historySession],
      initialMessages: {
        "sess-other": [
          { id: "h-u1", role: "user", content: "旧消息", createdAtMs: now - 9000 },
          {
            id: "h-a1",
            role: "assistant",
            content: "旧回复",
            createdAtMs: now - 8000,
            status: "completed",
          },
        ],
      },
    });
    render(<App />);

    await screen.findByText("旧回复");
    await userEvent.click(screen.getByRole("button", { name: "新建会话" }));
    const composer = screen.getByLabelText("输入消息");
    await submitText(composer, "跑编译检查");
    await waitFor(() => {
      expect(harness.channels.size).toBe(1);
    });

    const runId = [...harness.channels.keys()][0] as string;
    const bgSessionId = "sess-1";
    harness.emit(runId, { sessionId: bgSessionId, runId, seq: 0, type: "run_started" });
    harness.emit(runId, { sessionId: bgSessionId, runId, seq: 1, type: "step_started", stepIndex: 0 });
    harness.emit(runId, {
      sessionId: bgSessionId,
      runId,
      seq: 2,
      type: "tool_call_started",
      stepIndex: 0,
      toolUseId: "tu-bg",
      toolName: "terminal_exec",
      arguments: { command: "cargo check" },
    });

    // 切往“历史会话”，让刚发起的会话在后台运行并接收增量。
    await userEvent.click(screen.getByRole("button", { name: "历史会话" }));
    await screen.findByText("旧回复");

    harness.emit(runId, {
      sessionId: bgSessionId,
      runId,
      seq: 3,
      type: "tool_output_delta",
      stepIndex: 0,
      toolUseId: "tu-bg",
      channel: "stdout",
      text: "Checking background-crate\n",
    });

    // 后台增量不抢焦点：当前仍停留在历史会话。
    expect(screen.getByText("旧回复")).toBeInTheDocument();

    // 切回后台会话：T-036 流式时间轴默认展开，已归并的实时输出直接可见。
    await userEvent.click(screen.getByRole("button", { name: /^跑编译检查/ }));
    const capsule = await screen.findByRole("button", { name: /正在运行 cargo check/ });
    expect(capsule).toHaveAttribute("aria-expanded", "true");
    const detail = await screen.findByRole("region", { name: "运行 cargo check 的详情" });
    await waitFor(() => {
      expect(detail).toHaveTextContent("Checking background-crate");
    });

    // 同一帧内推送大量增量后立即收到 run_finished(cancelled)，增量必须先同步刷新再收口保留在当屏。
    for (let i = 0; i < 50; i += 1) {
      harness.emit(runId, {
        sessionId: bgSessionId,
        runId,
        seq: 4 + i,
        type: "tool_output_delta",
        stepIndex: 0,
        toolUseId: "tu-bg",
        channel: "stdout",
        text: `batch-line-${i}\n`,
      });
    }
    harness.emit(runId, {
      sessionId: bgSessionId,
      runId,
      seq: 54,
      type: "run_finished",
      outcome: "cancelled",
      usage: { inputTokens: 10, outputTokens: 2 },
      finishedAtMs: now,
    });

    // 取消后由过程流切入终态按步回溯视图，带实时输出的被中止终端保持展开以便继续阅读输出。
    await waitFor(() => {
      expect(screen.getByRole("region", { name: "运行 cargo check 的详情" })).toHaveTextContent(
        "batch-line-49",
      );
    });
    expect(screen.getByRole("button", { name: /^已停止 1 步/ })).toHaveAttribute("aria-expanded", "true");

    // 切离再切回该已取消会话：异常终态默认展开，历史投影显示“已中止”且不再保留已剥离的实时文本。
    await userEvent.click(screen.getByRole("button", { name: "历史会话" }));
    await screen.findByText("旧回复");
    await userEvent.click(screen.getByRole("button", { name: /^跑编译检查/ }));
    const stoppedCapsule = await screen.findByRole("button", { name: /^已停止 1 步/ });
    expect(stoppedCapsule).toHaveAttribute("aria-expanded", "true");
    const execRow = screen.getByRole("button", { name: /^运行 cargo check/ });
    await userEvent.click(execRow);
    const reloadedDetail = screen.getByRole("region", { name: "运行 cargo check 的详情" });
    expect(reloadedDetail).toHaveTextContent("已中止");
    expect(reloadedDetail).not.toHaveTextContent("Checking background-crate");
    expect(reloadedDetail).not.toHaveTextContent("batch-line-49");
  });

  it("T-036 跨块与跨步实时 text_delta 以 \\n\\n 同构拼接，流中按步展开，完成后自动收折且尊重手动切换", async () => {
    const harness = setupDesktopMock({ platform: "windows", apiKeyConfigured: true });
    render(<App />);

    await screen.findByRole("heading", { level: 1, name: "开始新对话" });
    await submitText(screen.getByLabelText("输入消息"), "分步分析代码");
    await waitFor(() => {
      expect(harness.channels.has("run-1")).toBe(true);
    });
    const base = { sessionId: "sess-1", runId: "run-1" };
    harness.emit("run-1", { ...base, seq: 0, type: "step_started", stepIndex: 0 });
    harness.emit("run-1", { ...base, seq: 1, type: "text_delta", stepIndex: 0, blockIndex: 0, delta: "第一段说明" });
    harness.emit("run-1", { ...base, seq: 2, type: "text_delta", stepIndex: 0, blockIndex: 1, delta: "第二段说明" });
    harness.emit("run-1", {
      ...base,
      seq: 3,
      type: "tool_call_started",
      stepIndex: 0,
      toolUseId: "tu-a",
      toolName: "file_read",
      arguments: { path: "src/app/App.tsx" },
    });
    harness.emit("run-1", {
      ...base,
      seq: 4,
      type: "tool_call_finished",
      stepIndex: 0,
      toolUseId: "tu-a",
      toolName: "file_read",
      output: { content: [{ type: "text", text: "1| ok" }], isError: false },
      durationMs: 5,
    });
    harness.emit("run-1", {
      ...base,
      seq: 5,
      type: "step_finished",
      stepIndex: 0,
      durationMs: 300,
      usage: { inputTokens: 40, outputTokens: 10 },
      stopReason: { kind: "tool_use" },
      model: "claude-sonnet-4-5",
    });
    harness.emit("run-1", { ...base, seq: 6, type: "step_started", stepIndex: 1 });
    harness.emit("run-1", { ...base, seq: 7, type: "text_delta", stepIndex: 1, blockIndex: 0, delta: "最终整理答复" });

    // T-052：流中默认过程叙事流直接左对齐分段呈现跨块与跨步文本；切至按步视图可核对精确归步。
    expect(screen.getByText("第一段说明")).toBeVisible();
    expect(screen.getByText("第二段说明")).toBeVisible();
    expect(screen.getByText("最终整理答复")).toBeVisible();
    await userEvent.click(screen.getByRole("button", { name: "切换为按步查看" }));
    const step0El = document.querySelector('[data-timeline-step="run-1:step:0"]') as HTMLElement;
    const step1El = document.querySelector('[data-timeline-step="run-1:step:1"]') as HTMLElement;
    expect(within(step0El).getByText("第一段说明")).toBeInTheDocument();
    expect(within(step0El).getByText("第二段说明")).toBeInTheDocument();
    expect(within(step1El).getByText("最终整理答复")).toBeVisible();

    harness.emit("run-1", {
      ...base,
      seq: 8,
      type: "step_finished",
      stepIndex: 1,
      durationMs: 200,
      usage: { inputTokens: 60, outputTokens: 20 },
      stopReason: { kind: "end_turn" },
      model: "claude-sonnet-4-5",
    });
    harness.emit("run-1", {
      ...base,
      seq: 9,
      type: "run_finished",
      outcome: "completed",
      usage: { inputTokens: 100, outputTokens: 30 },
      finishedAtMs: 1_733_100_011_000,
    });

    const summary = await screen.findByRole("button", { name: "已完成 2 步 500ms ↑100 ↓30" });
    expect(summary).toHaveAttribute("aria-expanded", "false");
    expect(screen.getAllByText("最终整理答复")).toHaveLength(1);
    const finalNode = screen.getByText("最终整理答复");
    expect(finalNode.closest("[data-step-timeline]")).toBeNull();

    // 第 2 轮：验证流中用户手动切换外层与单步后，run_finished(completed) 尊重用户选择不被抢夺，
    // 且实时 message.content 按 "\n\n" 同步（后续 thinking_delta 期间不误回落“正在思考”，失败时也不误现“本次回复未完成”）。
    await submitText(screen.getByLabelText("输入消息"), "第二轮手动切换测试");
    await waitFor(() => {
      expect(harness.channels.has("run-2")).toBe(true);
    });
    const base2 = { sessionId: "sess-1", runId: "run-2" };
    harness.emit("run-2", { ...base2, seq: 0, type: "step_started", stepIndex: 0 });
    harness.emit("run-2", { ...base2, seq: 1, type: "text_delta", stepIndex: 0, blockIndex: 0, delta: "手动轮段一" });
    harness.emit("run-2", { ...base2, seq: 2, type: "text_delta", stepIndex: 0, blockIndex: 1, delta: "手动轮段二" });
    harness.emit("run-2", { ...base2, seq: 3, type: "thinking_delta", stepIndex: 0, blockIndex: 2, delta: "继续推理" });
    // message.content 已同步为非空（"手动轮段一\n\n手动轮段二"），状态条保持“正在生成”而非“正在思考”。
    expect(screen.getByRole("status")).toHaveTextContent("正在生成");

    const liveOuter = within(screen.getByRole("status")).getByRole("button", { name: /正在生成/ });
    await userEvent.click(liveOuter);
    expect(liveOuter).toHaveAttribute("aria-expanded", "false");
    await userEvent.click(liveOuter);
    expect(liveOuter).toHaveAttribute("aria-expanded", "true");

    harness.emit("run-2", {
      ...base2,
      seq: 4,
      type: "step_finished",
      stepIndex: 0,
      durationMs: 150,
      usage: { inputTokens: 20, outputTokens: 10 },
      stopReason: { kind: "end_turn" },
      model: "claude-sonnet-4-5",
    });
    harness.emit("run-2", {
      ...base2,
      seq: 5,
      type: "run_finished",
      outcome: "completed",
      usage: { inputTokens: 20, outputTokens: 10 },
      finishedAtMs: 1_733_100_012_000,
    });

    const manualSummary = await screen.findByRole("button", { name: "已完成 1 步 150ms ↑20 ↓10" });
    expect(manualSummary).toHaveAttribute("aria-expanded", "true");
    // 底部正文以 "\n\n" 分为两段渲染且时间轴内不重复。
    expect(screen.getAllByText("手动轮段一")).toHaveLength(1);
    expect(screen.getAllByText("手动轮段二")).toHaveLength(1);
  });

  it("T-036 mergeDetailWithTerminal 对磁盘 fallback_step 去重并恢复异常/中止步态，补齐断流失败前正文/加密推理并同步 content", async () => {
    const now = Date.now();
    const otherSession: SessionSummaryDto = {
      id: "sess-other",
      title: "其他会话",
      model: "claude-sonnet-4-5",
      createdAtMs: now - 10_000,
      updatedAtMs: now - 5_000,
      isActive: false,
    };
    const harness = setupDesktopMock({
      platform: "windows",
      apiKeyConfigured: true,
      initialSessions: [otherSession],
      initialMessages: {
        "sess-other": [
          { id: "o-u1", role: "user", content: "hi", createdAtMs: now - 9000 },
          {
            id: "o-a1",
            role: "assistant",
            content: "hello",
            createdAtMs: now - 8000,
            status: "completed",
          },
        ],
      },
    });
    render(<App />);

    await screen.findByText("hello");
    await userEvent.click(screen.getByRole("button", { name: "新建会话" }));
    await submitText(screen.getByLabelText("输入消息"), "场景一兜底去重");
    await waitFor(() => {
      expect(harness.channels.has("run-1")).toBe(true);
    });
    // 切离到其他会话，后台步骤收到思考/正文/工具后因 append_traces 失败结束，磁盘仅落盘 fallback_step（m-fb:step）。
    await userEvent.click(screen.getByRole("button", { name: "其他会话" }));
    await screen.findByText("hello");

    const base1 = { sessionId: "sess-1", runId: "run-1" };
    harness.emit("run-1", { ...base1, seq: 0, type: "step_started", stepIndex: 0 });
    harness.emit("run-1", { ...base1, seq: 1, type: "thinking_delta", stepIndex: 0, blockIndex: 0, delta: "内存思考" });
    harness.emit("run-1", { ...base1, seq: 2, type: "text_delta", stepIndex: 0, blockIndex: 0, delta: "内存正文" });
    harness.emit("run-1", {
      ...base1,
      seq: 3,
      type: "tool_call_started",
      stepIndex: 0,
      toolUseId: "tu-fb",
      toolName: "file_read",
      arguments: { path: "a.rs" },
    });
    harness.emit("run-1", {
      ...base1,
      seq: 4,
      type: "tool_call_finished",
      stepIndex: 0,
      toolUseId: "tu-fb",
      toolName: "file_read",
      output: { content: [{ type: "text", text: "1| ok" }], isError: false },
      durationMs: 6,
    });
    harness.emit("run-1", {
      ...base1,
      seq: 5,
      type: "run_finished",
      outcome: "failed",
      usage: { inputTokens: 10, outputTokens: 5 },
      finishedAtMs: now,
      error: { code: "STORAGE_ERROR", message: "Trace 写入失败", retryable: false },
    });

    // 模拟磁盘 get_session_detail 返回 id 为 ":step" 的 fallback_step（append_messages 含工具结果已落盘，
    // 但 append_traces 失败导致硬编码 status: "completed"，合并必须恢复 failed 步态以展示步骤报错）。
    harness.messagesBySession.set("sess-1", [
      { id: "u-fb", role: "user", content: "场景一兜底去重", createdAtMs: now - 500 },
      {
        id: "m-fb",
        role: "assistant",
        content: "磁盘正文",
        createdAtMs: now,
        status: "completed",
        steps: [
          {
            id: "m-fb:step",
            stepIndex: 0,
            thinkingText: "磁盘脱敏思考 [REDACTED]",
            text: "磁盘正文",
            toolCalls: [
              {
                toolUseId: "tu-fb",
                toolName: "file_read",
                arguments: { path: "a.rs", api_key: "[REDACTED]" },
                output: { content: [{ type: "text", text: "1| ok" }], isError: false },
                status: "completed",
              },
            ],
            status: "completed",
          },
        ],
      },
    ]);

    await userEvent.click(screen.getByRole("button", { name: /^场景一兜底去重/ }));
    expect(await screen.findByRole("alert")).toHaveTextContent("Trace 写入失败");
    // 去重后只渲染 1 步（绝不把 run-1:step:0 重复追加成第 2 步），恢复 failed 步态使时间轴内可见“执行失败”+错误原因，
    // 并保留磁盘脱敏思考与正文。
    expect(document.querySelectorAll("[data-timeline-step]")).toHaveLength(1);
    expect(screen.getByText("磁盘正文")).toBeVisible();
    expect(screen.getByRole("button", { name: /推理 磁盘脱敏思考 \[REDACTED\]/ })).toBeVisible();
    const fallbackTimeline = document.querySelector("[data-step-timeline]") as HTMLElement;
    expect(within(fallbackTimeline).getByText("执行失败")).toBeVisible();
    expect(within(fallbackTimeline).getByText("Trace 写入失败")).toBeVisible();
    expect(screen.getAllByText(/Trace 写入失败/)).toHaveLength(1);

    // 场景一b：后台工具执行中被取消且未落 Trace（磁盘产出无出参 fallback_step），切回后工具恢复 cancelled 显示“已中止”。
    await userEvent.click(screen.getByRole("button", { name: "新建会话" }));
    await submitText(screen.getByLabelText("输入消息"), "场景一b取消兜底");
    await waitFor(() => {
      expect(harness.channels.has("run-2")).toBe(true);
    });
    await userEvent.click(screen.getByRole("button", { name: "其他会话" }));
    await screen.findByText("hello");

    const base1b = { sessionId: "sess-2", runId: "run-2" };
    harness.emit("run-2", { ...base1b, seq: 0, type: "step_started", stepIndex: 0 });
    harness.emit("run-2", {
      ...base1b,
      seq: 1,
      type: "tool_call_started",
      stepIndex: 0,
      toolUseId: "tu-cut",
      toolName: "terminal_exec",
      arguments: { command: "sleep 60" },
    });
    harness.emit("run-2", {
      ...base1b,
      seq: 2,
      type: "run_finished",
      outcome: "cancelled",
      usage: { inputTokens: 8, outputTokens: 1 },
      finishedAtMs: now + 100,
    });
    harness.messagesBySession.set("sess-2", [
      { id: "u-cut-fb", role: "user", content: "场景一b取消兜底", createdAtMs: now },
      {
        id: "m-cut-fb",
        role: "assistant",
        content: "",
        createdAtMs: now + 100,
        status: "completed",
        steps: [
          {
            id: "m-cut-fb:step",
            stepIndex: 0,
            toolCalls: [
              {
                toolUseId: "tu-cut",
                toolName: "terminal_exec",
                arguments: { command: "sleep 60", api_key: "[REDACTED]" },
                status: "completed",
              },
            ],
            status: "completed",
          },
        ],
      },
    ]);

    await userEvent.click(screen.getByRole("button", { name: /^场景一b取消兜底/ }));
    expect(await screen.findByText("已停止生成")).toBeVisible();
    expect(document.querySelectorAll("[data-timeline-step]")).toHaveLength(1);
    const cancelTimeline = document.querySelector("[data-step-timeline]") as HTMLElement;
    expect(within(cancelTimeline).getByText("已中止", { selector: "p" })).toHaveClass("text-fg-secondary");

    // 场景二：新建第 3 个后台会话，MessageStop 前断流失败，磁盘返回空 content 与无 text/thinking 的残缺 TraceEntry。
    await userEvent.click(screen.getByRole("button", { name: "新建会话" }));
    await submitText(screen.getByLabelText("输入消息"), "场景二断流补全");
    await waitFor(() => {
      expect(harness.channels.has("run-3")).toBe(true);
    });
    await userEvent.click(screen.getByRole("button", { name: "其他会话" }));
    await screen.findByText("hello");

    const base2 = { sessionId: "sess-3", runId: "run-3" };
    harness.emit("run-3", { ...base2, seq: 0, type: "step_started", stepIndex: 0 });
    harness.emit("run-3", { ...base2, seq: 1, type: "thinking_delta", stepIndex: 0, blockIndex: 0, delta: "断流前推理" });
    harness.emit("run-3", { ...base2, seq: 2, type: "redacted_thinking", stepIndex: 0, blockIndex: 1 });
    harness.emit("run-3", { ...base2, seq: 3, type: "text_delta", stepIndex: 0, blockIndex: 0, delta: "断流前段一" });
    harness.emit("run-3", { ...base2, seq: 4, type: "text_delta", stepIndex: 0, blockIndex: 1, delta: "断流前段二" });
    harness.emit("run-3", {
      ...base2,
      seq: 5,
      type: "run_finished",
      outcome: "failed",
      usage: { inputTokens: 12, outputTokens: 4 },
      finishedAtMs: now + 200,
      error: { code: "PROVIDER_ERROR", message: "流式连接中断", retryable: true },
    });

    harness.messagesBySession.set("sess-3", [
      { id: "u-cut", role: "user", content: "场景二断流补全", createdAtMs: now + 150 },
      {
        id: "run-3:step:0",
        role: "assistant",
        content: "",
        createdAtMs: now + 200,
        status: "failed",
        steps: [
          {
            id: "run-3:step:0",
            stepIndex: 0,
            durationMs: 250,
            toolCalls: [],
            status: "failed",
          },
        ],
      },
    ]);

    await userEvent.click(screen.getByRole("button", { name: /^场景二断流补全/ }));
    expect(await screen.findByText("断流前段一")).toBeVisible();
    expect(screen.getByText("断流前段二")).toBeVisible();
    // mergeDetailWithTerminal 必须同步更新 message.content，失败态不得误渲染“本次回复未完成”。
    expect(screen.queryByText("本次回复未完成")).toBeNull();
    // 展开推理行验证 hasRedactedThinking 已从快照完整恢复。
    await userEvent.click(screen.getByRole("button", { name: /推理 断流前推理/ }));
    expect(screen.getByRole("region", { name: "推理与 Token 详情" })).toHaveTextContent(
      "部分推理内容已由模型加密，无法查看",
    );
  });

  it("T-037 收到 step_started(model) 与 model_finished 后在 step_finished 前立即同步模型名与用量到界面", async () => {
    const harness = setupDesktopMock({
      platform: "windows",
      apiKeyConfigured: true,
    });
    render(<App />);

    await screen.findByText("开始新对话");
    await submitText(screen.getByLabelText("输入消息"), "验证实时模型刷新");
    await waitFor(() => {
      expect(harness.channels.has("run-1")).toBe(true);
    });
    const base = { sessionId: "sess-1", runId: "run-1" };
    harness.emit("run-1", {
      ...base,
      seq: 0,
      type: "step_started",
      stepIndex: 0,
      model: "router-auto",
    });

    // 切至按步视图核查 step_started 即时显示初始模型与 model_finished 实时刷新上游快照模型与用量。
    await userEvent.click(await screen.findByRole("button", { name: "切换为按步查看" }));
    expect(await screen.findByRole("button", { name: /模型响应 router-auto/ })).toBeInTheDocument();

    // model_finished 到达（尚未收到 step_finished），界面立即刷新为上游快照模型名与用量。
    harness.emit("run-1", {
      ...base,
      seq: 1,
      type: "model_finished",
      stepIndex: 0,
      model: "claude-sonnet-4-5-20250929",
      firstTokenMs: 240,
      modelDurationMs: 920,
      usage: { inputTokens: 120, outputTokens: 45 },
      stopReason: { kind: "tool_use" },
    });

    expect(
      await screen.findByRole("button", { name: /模型响应 claude-sonnet-4-5-20250929/ }),
    ).toBeInTheDocument();
    expect(screen.queryByRole("button", { name: /模型响应 router-auto/ })).toBeNull();
    // T-038/T-040：步头亦在 model_finished 到达后立即刷新为上游模型、TTFT、tok/s 与 ↑/↓。
    expect(
      screen.getByRole("button", {
        name: /^第 1 步 claude-sonnet-4-5-20250929 \d+\.\ds 首字 240ms 66\.2 tok\/s ↑120 ↓45$/,
      }),
    ).toBeVisible();
  });

  it("T-038 步 0 有落盘 Trace + 步 1 为 fallback_step 切回会话时补齐步指标并重算消息级 ↑/↓ 汇总条", async () => {
    const now = Date.now();
    const otherSession: SessionSummaryDto = {
      id: "sess-bg-other",
      title: "切换目标会话",
      model: "claude-sonnet-4-5",
      createdAtMs: now - 10_000,
      updatedAtMs: now - 5_000,
      isActive: false,
    };
    const harness = setupDesktopMock({
      platform: "windows",
      apiKeyConfigured: true,
      initialSessions: [otherSession],
      initialMessages: {
        "sess-bg-other": [
          { id: "o-u1", role: "user", content: "对比会话", createdAtMs: now - 9000 },
          {
            id: "o-a1",
            role: "assistant",
            content: "对比回复",
            createdAtMs: now - 8000,
            status: "completed",
          },
        ],
      },
    });
    render(<App />);

    await screen.findByText("对比回复");
    await userEvent.click(screen.getByRole("button", { name: "新建会话" }));
    await submitText(screen.getByLabelText("输入消息"), "两步部分落盘");
    await waitFor(() => {
      expect(harness.channels.has("run-1")).toBe(true);
    });
    // 切离到其他会话，后台完成步 0 后在步 1 取消，切回时触发 get_session_detail + mergeDetailWithTerminal。
    await userEvent.click(screen.getByRole("button", { name: "切换目标会话" }));
    await screen.findByText("对比回复");

    const base = { sessionId: "sess-1", runId: "run-1" };
    // 第 0 步完整结束（100/50）；第 1 步模型完成（200/80）后工具阶段取消。
    harness.emit("run-1", { ...base, seq: 0, type: "step_started", stepIndex: 0, model: "claude-sonnet-4-5" });
    harness.emit("run-1", {
      ...base,
      seq: 1,
      type: "step_finished",
      stepIndex: 0,
      durationMs: 900,
      firstTokenMs: 200,
      modelDurationMs: 700,
      usage: { inputTokens: 100, outputTokens: 50 },
      stopReason: { kind: "tool_use" },
      model: "claude-sonnet-4-5",
    });
    harness.emit("run-1", { ...base, seq: 2, type: "step_started", stepIndex: 1, model: "claude-sonnet-4-5" });
    harness.emit("run-1", { ...base, seq: 3, type: "text_delta", stepIndex: 1, blockIndex: 0, delta: "正在执行第二步" });
    harness.emit("run-1", {
      ...base,
      seq: 4,
      type: "model_finished",
      stepIndex: 1,
      model: "claude-sonnet-4-5-20250929",
      firstTokenMs: 300,
      modelDurationMs: 1100,
      usage: { inputTokens: 200, outputTokens: 80 },
      stopReason: { kind: "tool_use" },
    });
    harness.emit("run-1", {
      ...base,
      seq: 5,
      type: "run_finished",
      outcome: "cancelled",
      usage: { inputTokens: 300, outputTokens: 130 },
      finishedAtMs: now + 300,
    });

    // 模拟磁盘落盘：步 0 有 Trace（磁盘消息级 usage 仅统计了步 0 的 100/50），步 1 仅消息落盘产出 fallback_step。
    harness.messagesBySession.set("sess-1", [
      { id: "m-u1", role: "user", content: "两步部分落盘", createdAtMs: now + 200 },
      {
        id: "m-a1",
        role: "assistant",
        content: "正在执行第二步",
        createdAtMs: now + 300,
        status: "cancelled",
        usage: { inputTokens: 100, outputTokens: 50 },
        steps: [
          {
            id: "run-1:step:0",
            stepIndex: 0,
            model: "claude-sonnet-4-5",
            durationMs: 900,
            firstTokenMs: 200,
            modelDurationMs: 700,
            usage: { inputTokens: 100, outputTokens: 50 },
            stopReason: { kind: "tool_use" },
            toolCalls: [],
            status: "completed",
          },
          {
            id: "m-a2:step",
            stepIndex: 1,
            text: "正在执行第二步",
            toolCalls: [],
            status: "completed",
          },
        ],
      },
    ]);

    // 切回触发 get_session_detail + mergeDetailWithTerminal。
    await userEvent.click(screen.getByRole("button", { name: /^两步部分落盘/ }));

    // 外层汇总条须同步重算为 100 tok/s 与 ↑300 ↓130（而非停在残缺的 ↑100 ↓50），且第 2 步补齐上游模型、首字、速率与 ↑200 ↓80。
    expect(await screen.findByRole("button", { name: "已停止 2 步 900ms 100 tok/s ↑300 ↓130" })).toBeVisible();
    expect(
      screen.getByRole("button", {
        name: "第 1 步 claude-sonnet-4-5 900ms 首字 200ms 100 tok/s ↑100 ↓50",
      }),
    ).toBeVisible();
    expect(
      screen.getByRole("button", {
        name: "第 2 步 claude-sonnet-4-5-20250929 首字 300ms 100 tok/s ↑200 ↓80",
      }),
    ).toBeVisible();
  });

  it("T-039 App 实时处理 model_progress 刷新模型与首字，approval 挂起/恢复与取消收口保持无错误与状态同步", async () => {
    const timelineSpy = vi.mocked(StepTimeline);
    const latestStep = () => {
      const lastCall = timelineSpy.mock.calls[timelineSpy.mock.calls.length - 1];
      return lastCall?.[0].steps[0];
    };
    const harness = setupDesktopMock({ platform: "windows", apiKeyConfigured: true });
    render(<App />);

    await screen.findByRole("heading", { level: 1, name: "开始新对话" });
    await submitText(screen.getByLabelText("输入消息"), "验证实时进度接入");
    await waitFor(() => {
      expect(harness.channels.has("run-1")).toBe(true);
    });

    const nowSpy = vi.spyOn(Date, "now");
    try {
      const base = { sessionId: "sess-1", runId: "run-1" };
      nowSpy.mockReturnValue(1000);
      harness.emit("run-1", { ...base, seq: 0, type: "step_started", stepIndex: 0, model: "router-auto" });
      await userEvent.click(await screen.findByRole("button", { name: "切换为按步查看" }));
      expect(
        await screen.findByRole("button", { name: /^第 1 步 router-auto \d+\.\ds 等待首字 \d+\.\ds$/ }),
      ).toBeVisible();
      expect(screen.getByRole("status")).toHaveTextContent("等待模型响应");
      expect(latestStep()?.startedAtMs).toBe(1000);

      // 1. model_progress 在 model_finished 之前即刻刷新上游模型名、liveUsage（无 ↓0）与首字耗时。
      nowSpy.mockReturnValue(1100);
      harness.emit("run-1", {
        ...base,
        seq: 1,
        type: "model_progress",
        stepIndex: 0,
        model: "claude-sonnet-4-5-20250929",
        usage: { inputTokens: 1500, cacheReadTokens: 1000 },
      });
      nowSpy.mockReturnValue(1320);
      harness.emit("run-1", {
        ...base,
        seq: 2,
        type: "model_progress",
        stepIndex: 0,
        firstTokenMs: 320,
      });
      expect(
        await screen.findByRole("button", {
          name: /^第 1 步 claude-sonnet-4-5-20250929 \d+\.\ds 首字 320ms ↑1.5k 缓存 67%$/,
        }),
      ).toBeVisible();
      expect(document.querySelector('[data-token-direction="output"]')).toBeNull();
      expect(latestStep()?.liveUsage).toEqual({ inputTokens: 1500, cacheReadTokens: 1000 });
      expect(latestStep()?.firstTokenMs).toBe(320);

      // 2. 触发审批挂起与恢复均必须经 App.tsx syncSteps() 即时把 pausedAtMs / excludedWaitMs 推入 StepTimeline。
      nowSpy.mockReturnValue(2000);
      harness.emit("run-1", {
        ...base,
        seq: 3,
        type: "tool_call_started",
        stepIndex: 0,
        toolUseId: "tu-live-app",
        toolName: "terminal_exec",
        arguments: { command: "cargo test" },
      });
      await waitFor(() => {
        expect(latestStep()?.toolCalls[0]?.startedAtMs).toBe(2000);
      });

      nowSpy.mockReturnValue(5000);
      harness.emit("run-1", {
        ...base,
        seq: 4,
        type: "approval_requested",
        stepIndex: 0,
        toolUseId: "tu-live-app",
        toolName: "terminal_exec",
        arguments: { command: "cargo test" },
        reason: "执行测试需审批",
        riskLevel: "medium",
      });
      expect(await screen.findByText("请求执行终端命令")).toBeVisible();
      expect(screen.getByRole("status")).toHaveTextContent("等待审批");
      await waitFor(() => {
        expect(latestStep()?.pausedAtMs).toBe(5000);
        expect(latestStep()?.toolCalls[0]?.pausedAtMs).toBe(5000);
      });

      nowSpy.mockReturnValue(9500);
      harness.emit("run-1", {
        ...base,
        seq: 5,
        type: "approval_resolved",
        stepIndex: 0,
        toolUseId: "tu-live-app",
        approved: true,
      });
      await waitFor(() => {
        expect(latestStep()?.pausedAtMs).toBeUndefined();
        expect(latestStep()?.excludedWaitMs).toBe(4500);
        expect(latestStep()?.toolCalls[0]?.pausedAtMs).toBeUndefined();
        expect(latestStep()?.toolCalls[0]?.excludedWaitMs).toBe(4500);
      });

      // 3. 流中途取消收口后立即清空 liveUsage 与全部瞬态计时字段，且未收敛 0/0 不渲染虚构 Token 组。
      nowSpy.mockReturnValue(10_000);
      harness.emit("run-1", {
        ...base,
        seq: 6,
        type: "run_finished",
        outcome: "cancelled",
        usage: { inputTokens: 0, outputTokens: 0 },
        finishedAtMs: 10_000,
      });
      expect(await screen.findByText("已停止生成")).toBeVisible();
      expect(screen.getByRole("button", { name: "已停止 1 步" })).toBeVisible();
      expect(document.querySelector('[data-token-scope="summary"]')).toBeNull();
      await waitFor(() => {
        const closed = latestStep();
        expect(closed?.status).toBe("cancelled");
        expect("liveUsage" in (closed ?? {})).toBe(false);
        expect("startedAtMs" in (closed ?? {})).toBe(false);
        expect("pausedAtMs" in (closed ?? {})).toBe(false);
        expect("excludedWaitMs" in (closed ?? {})).toBe(false);
      });
    } finally {
      nowSpy.mockRestore();
    }
  });
});
