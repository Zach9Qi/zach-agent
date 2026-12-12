import { act, render, screen, waitFor, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { afterEach, describe, expect, it } from "vitest";

import type { SessionSummaryDto } from "@/types/ipc-chat";

import { App } from "./App";
import {
  makeDefaultStatus,
  resetDesktopTestEnv,
  setupDesktopMock,
  submitText,
} from "./tests/desktop-harness.test.helper";

afterEach(() => {
  resetDesktopTestEnv();
});

describe("App 桌面工作台：流式对话、步骤时间轴与进度投影", () => {
  it("流式多轮对话：切设置返回保留转录并支持 Escape 停止取消", async () => {
    const user = userEvent.setup({ delay: null });
    const harness = setupDesktopMock({ platform: "windows", apiKeyConfigured: true });
    render(<App />);

    await screen.findByRole("heading", { level: 1, name: "开始新对话" });
    await submitText(screen.getByLabelText("输入消息"), "第一轮提问", user);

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

    await user.click(screen.getByRole("button", { name: "设置" }));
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

    await user.click(screen.getByRole("button", { name: "返回对话" }));
    const transcript = screen.getByLabelText("对话记录");
    expect(within(transcript).getByText("第一轮提问")).toBeInTheDocument();
    expect(within(transcript).getByText("第一段回复")).toBeInTheDocument();
    expect(within(transcript).getByText("第二段补充完成")).toBeInTheDocument();

    await submitText(screen.getByLabelText("输入消息"), "第二轮继续", user);
    await waitFor(() => {
      expect(harness.sendInputs[1]).toEqual({ sessionId: "sess-1", content: "第二轮继续" });
    });

    await user.keyboard("{Escape}");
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
  });

  it("多会话独立运行态：流式中新建会话不中断旧流、左栏显示呼吸点并隔离并发增量", async () => {
    const user = userEvent.setup({ delay: null });
    const harness = setupDesktopMock({ platform: "windows", apiKeyConfigured: true });
    render(<App />);

    await screen.findByRole("heading", { level: 1, name: "开始新对话" });
    await submitText(screen.getByLabelText("输入消息"), "后台流式会话", user);
    await waitFor(() => {
      expect(harness.sendInputs).toEqual([{ sessionId: null, content: "后台流式会话" }]);
    });

    await user.click(screen.getByRole("button", { name: "新建会话" }));
    expect(harness.cancelInputs).toHaveLength(0);
    expect(screen.getByRole("heading", { level: 1, name: "开始新对话" })).toBeInTheDocument();

    const bgRow = document.querySelector("[data-session-id='sess-1']") as HTMLElement;
    expect(within(bgRow).getByLabelText("正在生成")).toBeInTheDocument();
    expect(within(bgRow).getByRole("button", { name: "删除会话：后台流式会话" })).toBeDisabled();

    harness.emit("run-1", {
      sessionId: "sess-1",
      runId: "run-1",
      seq: 0,
      type: "text_delta",
      stepIndex: 0,
      blockIndex: 0,
      delta: "后台持续生成的内容",
    });
    expect(screen.queryByText("后台持续生成的内容")).not.toBeInTheDocument();

    await submitText(screen.getByLabelText("输入消息"), "第二个独立会话", user);
    await waitFor(() => {
      expect(harness.sendInputs[1]).toEqual({ sessionId: null, content: "第二个独立会话" });
    });
    harness.emit("run-2", {
      sessionId: "sess-2",
      runId: "run-2",
      seq: 0,
      type: "text_delta",
      stepIndex: 0,
      blockIndex: 0,
      delta: "会话二的独立回复",
    });
    expect(screen.getByText("会话二的独立回复")).toBeInTheDocument();
    expect(screen.queryByText("后台持续生成的内容")).not.toBeInTheDocument();

    await user.click(within(bgRow).getByRole("button", { name: /^后台流式会话/ }));
    expect(screen.getByText("后台持续生成的内容")).toBeInTheDocument();
    expect(screen.getByRole("button", { name: "停止生成" })).toBeInTheDocument();

    harness.emit("run-1", {
      sessionId: "sess-1",
      runId: "run-1",
      seq: 1,
      type: "run_finished",
      outcome: "completed",
      usage: { inputTokens: 9, outputTokens: 10 },
      finishedAtMs: 1_733_100_003_000,
    });
    await waitFor(() => {
      expect(within(bgRow).queryByLabelText("正在生成")).not.toBeInTheDocument();
    });
    expect(within(bgRow).getByRole("button", { name: "删除会话：后台流式会话" })).not.toBeDisabled();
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
    await userEvent.click(screen.getByRole("button", { name: "发送" }), { delay: null });
    expect(await screen.findByRole("alert")).toHaveTextContent("当前会话仍在生成中");

    await userEvent.click(screen.getByRole("button", { name: "发送" }), { delay: null });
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

    await userEvent.click(screen.getByRole("button", { name: "新建会话" }), { delay: null });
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

    await userEvent.keyboard("{Escape}", { delay: null });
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
    await userEvent.click(screen.getByRole("button", { name: "新建会话" }), { delay: null });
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
    await userEvent.click(within(row).getByRole("button", { name: "后台失败测试" }), { delay: null });

    expect(await screen.findByRole("alert")).toHaveTextContent("上游返回 503");
    expect(screen.getByText("本次回复未完成")).toBeInTheDocument();

    // 再发第 2 轮并切走，后台部分输出后 cancelled，切回后 get_session_detail 的静态 completed 不得覆盖“已停止生成”。
    await submitText(screen.getByLabelText("输入消息"), "后台取消测试");
    await waitFor(() => {
      expect(harness.channels.has("run-2")).toBe(true);
    });
    await userEvent.click(screen.getByRole("button", { name: "新建会话" }), { delay: null });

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

    await userEvent.click(within(row).getByRole("button", { name: "后台失败测试" }), { delay: null });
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
    await userEvent.click(capsule, { delay: null });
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

    await userEvent.click(screen.getByRole("button", { name: "停止生成" }), { delay: null });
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
    // T-036：取消终态外层与异常步保持展开，工具行直接可见且不触发错误告警。
    expect(capsule).toHaveAttribute("aria-expanded", "true");
    expect(transcript.querySelector(".animate-breathe")).toBeNull();
    expect(screen.getByText("已停止生成")).toBeInTheDocument();
    const toolRow = screen.getByRole("button", { name: /run_cmd sleep 60/ });
    expect(toolRow).toBeVisible();
    expect(toolRow.querySelector(".animate-breathe")).toBeNull();
    expect(screen.getByText("已中止", { selector: "p" })).toBeVisible();
    expect(within(transcript).queryByRole("alert")).toBeNull();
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
    const note = screen.getByRole("alert");
    expect(note).toHaveTextContent("磁盘只读");
    await userEvent.click(toolRow, { delay: null });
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
    expect(within(abnormal as HTMLElement).getByRole("alert")).toHaveTextContent("上游返回 503");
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
    await userEvent.click(screen.getByRole("button", { name: "新建会话" }), { delay: null });
    expect(screen.queryByRole("button", { name: "停止生成" })).not.toBeInTheDocument();
    expect(screen.getByRole("button", { name: "发送" })).toBeInTheDocument();

    await userEvent.keyboard("{Escape}", { delay: null });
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
      approvalMode: "auto_edit",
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
    await userEvent.click(screen.getByRole("button", { name: "新建会话" }), { delay: null });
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
      toolName: "exec",
      arguments: { command: "cargo check" },
    });

    // 切往“历史会话”，让刚发起的会话在后台运行并接收增量。
    await userEvent.click(screen.getByRole("button", { name: "历史会话" }), { delay: null });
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
    await userEvent.click(screen.getByRole("button", { name: /^跑编译检查/ }), { delay: null });
    const capsule = await screen.findByRole("button", { name: /正在运行 cargo check/ });
    expect(capsule).toHaveAttribute("aria-expanded", "true");
    const detail = await screen.findByRole("region", { name: "运行 cargo check 的详情" });
    await waitFor(() => {
      expect(detail).toHaveTextContent("Checking background-crate");
    });

    // 同一帧内推送连续增量后立即收到 run_finished(cancelled)，增量必须先同步刷新再收口保留在当屏。
    for (let i = 0; i < 6; i += 1) {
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
      seq: 10,
      type: "run_finished",
      outcome: "cancelled",
      usage: { inputTokens: 10, outputTokens: 2 },
      finishedAtMs: now,
    });

    // 取消后由过程流切入终态按步回溯视图，带实时输出的被中止终端保持展开以便继续阅读输出。
    await waitFor(() => {
      expect(screen.getByRole("region", { name: "运行 cargo check 的详情" })).toHaveTextContent(
        "batch-line-5",
      );
    });
    expect(screen.getByRole("button", { name: /^已停止 1 步/ })).toHaveAttribute("aria-expanded", "true");

    // 切离再切回该已取消会话：异常终态默认展开，历史投影显示“已中止”且不再保留已剥离的实时文本。
    await userEvent.click(screen.getByRole("button", { name: "历史会话" }), { delay: null });
    await screen.findByText("旧回复");
    await userEvent.click(screen.getByRole("button", { name: /^跑编译检查/ }), { delay: null });
    const stoppedCapsule = await screen.findByRole("button", { name: /^已停止 1 步/ });
    expect(stoppedCapsule).toHaveAttribute("aria-expanded", "true");
    const execRow = screen.getByRole("button", { name: /^运行 cargo check/ });
    expect(within(execRow).getByText("已中止", { selector: "[data-tool-status]" })).toBeVisible();
    await userEvent.click(execRow, { delay: null });
    const reloadedDetail = screen.getByRole("region", { name: "运行 cargo check 的详情" });
    expect(reloadedDetail).not.toHaveTextContent("已中止");
    expect(reloadedDetail).not.toHaveTextContent("Checking background-crate");
    expect(reloadedDetail).not.toHaveTextContent("batch-line-5");
  });

});
