import { render, screen, waitFor, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { afterEach, describe, expect, it, vi } from "vitest";

import { StepTimeline } from "@/features/chat/timeline/StepTimeline";
import type * as StepTimelineModule from "@/features/chat/timeline/StepTimeline";
import type { SessionSummaryDto } from "@/types/ipc-chat";

import { App } from "./App";
import {
  resetDesktopTestEnv,
  setupDesktopMock,
  submitText,
} from "./tests/desktop-harness.test.helper";

vi.mock("@/features/chat/timeline/StepTimeline", async (importOriginal) => {
  const actual = await importOriginal<typeof StepTimelineModule>();
  const ActualStepTimeline = actual.StepTimeline;
  return {
    ...actual,
    StepTimeline: vi.fn((props: StepTimelineModule.StepTimelineProps) => (
      <ActualStepTimeline {...props} />
    )),
  };
});

afterEach(() => {
  resetDesktopTestEnv();
});

describe("App 桌面工作台：流式步骤归并、兜底去重与进度指标同步", () => {
  it("T-036 跨块与跨步实时 text_delta 以 \\n\\n 同构拼接，流中按步展开，完成后自动收折且尊重手动切换", async () => {
    const user = userEvent.setup({ delay: null });
    const harness = setupDesktopMock({ platform: "windows", apiKeyConfigured: true });
    render(<App />);

    await screen.findByRole("heading", { level: 1, name: "开始新对话" });
    await submitText(screen.getByLabelText("输入消息"), "分步分析代码", user);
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
      toolName: "read",
      arguments: { path: "src/app/App.tsx" },
    });
    harness.emit("run-1", {
      ...base,
      seq: 4,
      type: "tool_call_finished",
      stepIndex: 0,
      toolUseId: "tu-a",
      toolName: "read",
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
    await user.click(screen.getByRole("button", { name: "切换为按步查看" }));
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
    await submitText(screen.getByLabelText("输入消息"), "第二轮手动切换测试", user);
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
    await user.click(liveOuter);
    expect(liveOuter).toHaveAttribute("aria-expanded", "false");
    await user.click(liveOuter);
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

  it("T-036 mergeDetailWithTerminal 对磁盘 fallback_step 去重并恢复异常与中止步态", async () => {
    const user = userEvent.setup({ delay: null });
    const now = Date.now();
    const otherSession: SessionSummaryDto = {
      id: "sess-other",
      title: "其他会话",
      model: "claude-sonnet-4-5",
      approvalMode: "auto_edit",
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
    await user.click(screen.getByRole("button", { name: "新建会话" }));
    await submitText(screen.getByLabelText("输入消息"), "场景一兜底去重", user);
    await waitFor(() => {
      expect(harness.channels.has("run-1")).toBe(true);
    });
    await user.click(screen.getByRole("button", { name: "其他会话" }));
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
      toolName: "read",
      arguments: { path: "a.rs" },
    });
    harness.emit("run-1", {
      ...base1,
      seq: 4,
      type: "tool_call_finished",
      stepIndex: 0,
      toolUseId: "tu-fb",
      toolName: "read",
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
                toolName: "read",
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

    await user.click(screen.getByRole("button", { name: /^场景一兜底去重/ }));
    expect(await screen.findByRole("alert")).toHaveTextContent("Trace 写入失败");
    expect(document.querySelectorAll("[data-timeline-step]")).toHaveLength(1);
    expect(screen.getByText("磁盘正文")).toBeVisible();
    expect(screen.getByRole("button", { name: /推理 磁盘脱敏思考 \[REDACTED\]/ })).toBeVisible();
    const fallbackTimeline = document.querySelector("[data-step-timeline]") as HTMLElement;
    expect(within(fallbackTimeline).getByText("执行失败")).toBeVisible();
    expect(screen.getAllByText(/Trace 写入失败/)).toHaveLength(1);

    // 后台工具执行中被取消且未落 Trace（无出参 fallback_step），切回后恢复 cancelled 显示“已中止”。
    await user.click(screen.getByRole("button", { name: "新建会话" }));
    await submitText(screen.getByLabelText("输入消息"), "场景一b取消兜底", user);
    await waitFor(() => {
      expect(harness.channels.has("run-2")).toBe(true);
    });
    await user.click(screen.getByRole("button", { name: "其他会话" }));
    await screen.findByText("hello");

    const base1b = { sessionId: "sess-2", runId: "run-2" };
    harness.emit("run-2", { ...base1b, seq: 0, type: "step_started", stepIndex: 0 });
    harness.emit("run-2", {
      ...base1b,
      seq: 1,
      type: "tool_call_started",
      stepIndex: 0,
      toolUseId: "tu-cut",
      toolName: "exec",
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
                toolName: "exec",
                arguments: { command: "sleep 60", api_key: "[REDACTED]" },
                status: "completed",
              },
            ],
            status: "completed",
          },
        ],
      },
    ]);

    await user.click(screen.getByRole("button", { name: /^场景一b取消兜底/ }));
    expect(await screen.findByText("已停止生成")).toBeVisible();
    expect(document.querySelectorAll("[data-timeline-step]")).toHaveLength(1);
    const cancelTimeline = document.querySelector("[data-step-timeline]") as HTMLElement;
    expect(within(cancelTimeline).getByText("已中止", { selector: "[data-tool-status]" })).toBeVisible();
    expect(within(cancelTimeline).queryByRole("alert")).toBeNull();
  });

  it("T-036 mergeDetailWithTerminal 补齐断流失败前正文与加密推理并同步 content", async () => {
    const user = userEvent.setup({ delay: null });
    const now = Date.now();
    const otherSession: SessionSummaryDto = {
      id: "sess-other",
      title: "其他会话",
      model: "claude-sonnet-4-5",
      approvalMode: "auto_edit",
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
          { id: "o-a1", role: "assistant", content: "hello", createdAtMs: now - 8000, status: "completed" },
        ],
      },
    });
    render(<App />);

    await screen.findByText("hello");
    await user.click(screen.getByRole("button", { name: "新建会话" }));
    await submitText(screen.getByLabelText("输入消息"), "场景二断流补全", user);
    await waitFor(() => {
      expect(harness.channels.has("run-1")).toBe(true);
    });
    await user.click(screen.getByRole("button", { name: "其他会话" }));
    await screen.findByText("hello");

    const base = { sessionId: "sess-1", runId: "run-1" };
    harness.emit("run-1", { ...base, seq: 0, type: "step_started", stepIndex: 0 });
    harness.emit("run-1", { ...base, seq: 1, type: "thinking_delta", stepIndex: 0, blockIndex: 0, delta: "断流前推理" });
    harness.emit("run-1", { ...base, seq: 2, type: "redacted_thinking", stepIndex: 0, blockIndex: 1 });
    harness.emit("run-1", { ...base, seq: 3, type: "text_delta", stepIndex: 0, blockIndex: 0, delta: "断流前段一" });
    harness.emit("run-1", { ...base, seq: 4, type: "text_delta", stepIndex: 0, blockIndex: 1, delta: "断流前段二" });
    harness.emit("run-1", {
      ...base,
      seq: 5,
      type: "run_finished",
      outcome: "failed",
      usage: { inputTokens: 12, outputTokens: 4 },
      finishedAtMs: now + 200,
      error: { code: "PROVIDER_ERROR", message: "流式连接中断", retryable: true },
    });

    harness.messagesBySession.set("sess-1", [
      { id: "u-cut", role: "user", content: "场景二断流补全", createdAtMs: now + 150 },
      {
        id: "run-1:step:0",
        role: "assistant",
        content: "",
        createdAtMs: now + 200,
        status: "failed",
        steps: [{ id: "run-1:step:0", stepIndex: 0, durationMs: 250, toolCalls: [], status: "failed" }],
      },
    ]);

    await user.click(screen.getByRole("button", { name: /^场景二断流补全/ }));
    expect(await screen.findByText("断流前段一")).toBeVisible();
    expect(screen.getByText("断流前段二")).toBeVisible();
    expect(screen.queryByText("本次回复未完成")).toBeNull();
    await user.click(screen.getByRole("button", { name: /推理 断流前推理/ }));
    expect(screen.getByRole("region", { name: "推理与 Token 详情" })).toHaveTextContent(
      "部分推理内容已由模型加密，无法查看",
    );
  });

  it("T-037 收到 step_started(model) 与 model_finished 后在 step_finished 前立即同步模型名与用量到界面", async () => {
    const user = userEvent.setup({ delay: null });
    const harness = setupDesktopMock({
      platform: "windows",
      apiKeyConfigured: true,
    });
    render(<App />);

    await screen.findByText("开始新对话");
    await submitText(screen.getByLabelText("输入消息"), "验证实时模型刷新", user);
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

    // 切至按步视图核查 step_started 即时显示初始模型与 model_finished 实时刷新上游快照模型与用量；
    // 步内模型响应行不重复复读步头模型名。
    await user.click(await screen.findByRole("button", { name: "切换为按步查看" }));
    expect(await screen.findByRole("button", { name: /^第 1 步 router-auto/ })).toBeInTheDocument();
    expect(screen.getByRole("button", { name: /^模型响应/ })).toBeInTheDocument();
    expect(screen.queryByRole("button", { name: /模型响应 router-auto/ })).toBeNull();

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

    // T-038/T-040：步头在 model_finished 到达后立即刷新为上游模型、TTFT、tok/s 与 ↑/↓。
    expect(
      await screen.findByRole("button", {
        name: /^第 1 步 claude-sonnet-4-5-20250929 \d+\.\ds 首字 240ms 66\.2 tok\/s ↑120 ↓45$/,
      }),
    ).toBeVisible();
    expect(screen.queryByRole("button", { name: /^第 1 步 router-auto/ })).toBeNull();
    expect(screen.queryByRole("button", { name: /模型响应 claude-sonnet-4-5-20250929/ })).toBeNull();
  });

  it("T-038 步 0 有落盘 Trace + 步 1 为 fallback_step 切回会话时补齐步指标并重算消息级 ↑/↓ 汇总条", async () => {
    const user = userEvent.setup({ delay: null });
    const now = Date.now();
    const otherSession: SessionSummaryDto = {
      id: "sess-bg-other",
      title: "切换目标会话",
      model: "claude-sonnet-4-5",
      approvalMode: "auto_edit",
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
    await user.click(screen.getByRole("button", { name: "新建会话" }));
    await submitText(screen.getByLabelText("输入消息"), "两步部分落盘", user);
    await waitFor(() => {
      expect(harness.channels.has("run-1")).toBe(true);
    });
    // 切离到其他会话，后台完成步 0 后在步 1 取消，切回时触发 get_session_detail + mergeDetailWithTerminal。
    await user.click(screen.getByRole("button", { name: "切换目标会话" }));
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
    await user.click(screen.getByRole("button", { name: /^两步部分落盘/ }));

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
    const user = userEvent.setup({ delay: null });
    const timelineSpy = vi.mocked(StepTimeline);
    const latestStep = () => {
      const lastCall = timelineSpy.mock.calls[timelineSpy.mock.calls.length - 1];
      return lastCall?.[0].steps[0];
    };
    const harness = setupDesktopMock({ platform: "windows", apiKeyConfigured: true });
    render(<App />);

    await screen.findByRole("heading", { level: 1, name: "开始新对话" });
    await submitText(screen.getByLabelText("输入消息"), "验证实时进度接入", user);
    await waitFor(() => {
      expect(harness.channels.has("run-1")).toBe(true);
    });

    const nowSpy = vi.spyOn(Date, "now");
    try {
      const base = { sessionId: "sess-1", runId: "run-1" };
      nowSpy.mockReturnValue(1000);
      harness.emit("run-1", { ...base, seq: 0, type: "step_started", stepIndex: 0, model: "router-auto" });
      await user.click(await screen.findByRole("button", { name: "切换为按步查看" }));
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
        toolName: "exec",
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
        toolName: "exec",
        arguments: { command: "cargo test" },
        reason: "执行测试需审批",
        rememberOptions: [],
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
