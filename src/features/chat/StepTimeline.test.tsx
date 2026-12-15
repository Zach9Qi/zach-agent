import { render, screen, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { describe, expect, it } from "vitest";

import type { ChatStreamEvent, TraceStepDto } from "@/types/ipc-chat";
import type { TimelineStep } from "@/types/ui-chat";

import { MULTI_TOOL_STEP, timelineList } from "./tests/step-timeline-fixtures.test.helper";
import { applyStepEvent, closeRunningSteps } from "./timeline/step-reducer";
import { StepTimeline } from "./timeline/StepTimeline";

const rowOf = (btnName: RegExp | string) =>
  screen.getByRole("button", { name: btnName }).closest("li") as HTMLElement;

describe("StepTimeline", () => {
  it("完成态胶囊默认收折并展示摘要指标，运行态展示呼吸点与 role=status 且支持视图切换", async () => {
    const user = userEvent.setup({ delay: null });
    const { rerender } = render(<StepTimeline steps={[MULTI_TOOL_STEP]} summary="已完成 1 步" />);

    const capsule = screen.getByRole("button", { name: "已完成 1 步 1.5s ↑100 ↓20" });
    expect(capsule).toHaveAttribute("aria-expanded", "false");
    // eslint-disable-next-line test-guard/no-brittle-selectors -- 验证完成态胶囊不渲染运行态呼吸脉冲动画元素
    expect(capsule.querySelector('[aria-hidden="true"] .animate-ping')).toBeNull();
    await user.click(capsule);
    expect(capsule).toHaveAttribute("aria-expanded", "true");
    expect(timelineList()).toBeInTheDocument();

    rerender(
      <StepTimeline
        running
        status="streaming"
        steps={[{ ...MULTI_TOOL_STEP, status: "running" }]}
        summary="正在读取 src/app/App.tsx"
        summaryUsage={{ inputTokens: 80, outputTokens: 12 }}
      />,
    );
    expect(screen.getByRole("status")).toHaveTextContent("正在读取 src/app/App.tsx");
    expect(screen.queryByRole("button", { name: /^第 1 步/ })).toBeNull();
    await user.click(screen.getByRole("button", { name: "切换为按步查看" }));
    expect(screen.getByRole("button", { name: /^第 1 步/ })).toBeInTheDocument();
  });

  it("单步多工具各自成行并独立展开脱敏详情，纯加密推理不可展开", async () => {
    const user = userEvent.setup({ delay: null });
    render(<StepTimeline steps={[MULTI_TOOL_STEP]} summary="已完成 1 步" />);
    await user.click(screen.getByRole("button", { name: /^已完成 1 步/ }));

    expect(screen.getByRole("button", { name: /^第 1 步 1\.5s ↑100 ↓20/ })).toHaveAttribute("aria-expanded", "true");
    expect(within(rowOf(/^列出/)).queryByRole("alert")).toBeNull();
    const errRow = rowOf(/^读取 \/etc\/shadow/);
    expect(errRow.querySelector(":scope > p")).toHaveTextContent("permission denied: [REDACTED]");

    await user.click(screen.getByRole("button", { name: /推理 先检查目录/ }));
    expect(screen.getByRole("region", { name: "推理与 Token 详情" })).toHaveTextContent("上行100");
    await user.click(screen.getByRole("button", { name: /^读取 \/etc\/shadow/ }));
    expect(screen.getByRole("region", { name: "读取 /etc/shadow 的详情" })).toHaveTextContent("[REDACTED]");

    render(
      <StepTimeline
        steps={[{ id: "red:0", stepIndex: 0, hasRedactedThinking: true, toolCalls: [], status: "completed" }]}
        summary="已完成 1 步"
      />,
    );
    await user.click(screen.getAllByRole("button", { name: /^已完成 1 步/ })[1] as HTMLElement);
    const redBtn = screen.getByRole("button", { name: /^推理 内容已加密/ });
    expect(redBtn).toHaveAttribute("aria-expanded", "false");
    await user.click(redBtn);
    expect(screen.getAllByRole("region", { name: "推理与 Token 详情" }).at(-1)).toHaveTextContent(
      "部分推理内容已由模型加密，无法查看",
    );
  });

  it("纯文本/失败/已取消步骤正确投影，cancelled 工具保持中性“已中止”而不误取退出码", async () => {
    const user = userEvent.setup({ delay: null });
    const cancelledStep: TimelineStep = {
      id: "c:0",
      stepIndex: 0,
      toolCalls: [
        { toolUseId: "c1", toolName: "bash", arguments: { cmd: "sleep 10" }, output: { content: [{ type: "text", text: "partial" }], isError: false }, status: "cancelled" },
        { toolUseId: "c2", toolName: "exec", arguments: { command: "sleep 60" }, output: { content: [{ type: "text", text: "exit 1" }], isError: true }, status: "cancelled" },
      ],
      status: "cancelled",
    };
    const { rerender } = render(
      <StepTimeline status="failed" steps={[{ id: "f:0", stepIndex: 0, error: "模型超时", toolCalls: [], status: "failed" }]} summary="未完成 1 步" />,
    );
    expect(screen.getByRole("button", { name: /^未完成 1 步/ })).toHaveAttribute("aria-expanded", "true");
    expect(screen.getByText("模型超时")).toBeVisible();

    rerender(<StepTimeline status="cancelled" steps={[cancelledStep]} summary="已停止 1 步" />);
    const bashRow = rowOf(/^bash sleep 10/);
    expect(within(bashRow).getByText("已中止")).toBeVisible();
    await user.click(within(bashRow).getByRole("button"));
    expect(screen.getByRole("region", { name: "bash sleep 10 的详情" })).toHaveTextContent("partial");

    const execRow = rowOf(/^运行 sleep 60/);
    expect(within(execRow).getByText("已中止")).toBeVisible();
    expect(within(execRow).queryByText("退出码 1")).toBeNull();
    expect(within(execRow).queryByRole("alert")).toBeNull();
  });

  it("内置工具友好标签、exec 退出码、历史 DTO 与实时归并一致性", async () => {
    const user = userEvent.setup({ delay: null });
    render(
      <StepTimeline
        steps={[
          {
            id: "bi:0",
            stepIndex: 0,
            toolCalls: [
              { toolUseId: "t-ok", toolName: "exec", arguments: { command: "cargo test" }, output: { content: [{ type: "text", text: "exit 0\nok\n" }], isError: false }, durationMs: 50, status: "completed" },
              { toolUseId: "t-fail", toolName: "exec", arguments: { command: "cargo check" }, output: { content: [{ type: "text", text: "exit 1\nerr\n" }], isError: true }, durationMs: 1200, status: "error" },
              { toolUseId: "t-blk", toolName: "exec", arguments: { command: "rm -rf /" }, output: { content: [{ type: "text", text: "命令命中内置高危拦截基线\n详情" }], isError: true }, durationMs: 1, status: "error" },
            ],
            status: "completed",
          },
        ]}
        summary="已完成 1 步"
      />,
    );
    await user.click(screen.getByRole("button", { name: /^已完成 1 步/ }));

    await user.click(screen.getByRole("button", { name: /^运行 cargo test/ }));
    const okDetail = screen.getByRole("region", { name: "运行 cargo test 的详情" });
    expect(okDetail).not.toHaveTextContent("退出码 0");
    expect(okDetail.querySelector("code")).toHaveTextContent("cargo test");
    expect(within(okDetail).getByRole("button", { name: "复制命令" })).toBeVisible();

    const failBtn = screen.getByRole("button", { name: /^运行 cargo check/ });
    expect(within(failBtn).getByText("退出码 1")).toBeVisible();
    expect(failBtn.closest("li")?.querySelector(":scope > p")).toBeNull();
    expect(within(rowOf(/^运行 rm -rf/)).getByText("命令命中内置高危拦截基线", { selector: "li > p" })).toBeVisible();

    const args = { path: "src/lib.rs", edits: [{ old: "fn a() {\n  old();\n}", new: "fn a() {\n  new();\n}" }] };
    const output = { content: [{ type: "text" as const, text: "edited src/lib.rs (1 edit(s), +1 -1)" }], isError: false };
    const history: TraceStepDto = { id: "h:0", stepIndex: 0, toolCalls: [{ toolUseId: "h1", toolName: "edit", arguments: args, output, durationMs: 5, status: "completed" }], status: "completed" };
    const liveEvents = [
      { type: "tool_call_started", stepIndex: 0, toolUseId: "h1", toolName: "edit", arguments: args },
      { type: "tool_call_finished", stepIndex: 0, toolUseId: "h1", toolName: "edit", output, durationMs: 5 },
    ] satisfies ChatStreamEvent[];
    const live = liveEvents.reduce<TimelineStep[]>((acc, ev) => applyStepEvent(acc, "h", ev), []);

    const capture = async (steps: TimelineStep[]) => {
      const { unmount } = render(<StepTimeline steps={steps} summary="一致性" />);
      await user.click(screen.getByRole("button", { name: /^一致性/ }));
      const rowBtn = screen.getByRole("button", { name: /^编辑 src\/lib\.rs/ });
      await user.click(rowBtn);
      const res = { row: rowBtn.textContent, detail: screen.getByRole("region", { name: "编辑 src/lib.rs 的详情" }).textContent };
      unmount();
      return res;
    };
    expect(await capture(live)).toEqual(await capture([history]));
  });

  it("运行中 exec 自动展开实时输出与截断提示、手动收起不被抢夺、完成转按需展开、cancelled 保留实时输出", async () => {
    const user = userEvent.setup({ delay: null });
    const liveSteps: TimelineStep[] = [
      {
        id: "r:0",
        stepIndex: 0,
        status: "running",
        toolCalls: [{ toolUseId: "tu-t", toolName: "exec", arguments: { command: "cargo test" }, status: "running", liveOutput: { text: "line 1\nline 2\n", truncated: true } }],
      },
    ];
    const { rerender } = render(<StepTimeline running status="streaming" steps={liveSteps} summary="正在运行 cargo test" />);

    const execBtn = screen.getByRole("button", { name: /^运行 cargo test/ });
    expect(execBtn).toHaveAttribute("aria-expanded", "true");
    const detail = screen.getByRole("region", { name: "运行 cargo test 的详情" });
    expect(detail).toHaveTextContent("仅显示最近 64 KiB 输出");
    expect(detail).toHaveTextContent("line 1");

    await user.click(execBtn);
    expect(execBtn).toHaveAttribute("aria-expanded", "false");
    rerender(<StepTimeline running status="streaming" steps={liveSteps} summary="正在运行 cargo test" />);
    expect(execBtn).toHaveAttribute("aria-expanded", "false");

    const doneSteps = applyStepEvent(liveSteps, "r", { type: "tool_call_finished", stepIndex: 0, toolUseId: "tu-t", toolName: "exec", output: { content: [{ type: "text", text: "exit 0\nall passed\n" }], isError: false }, durationMs: 420 });
    rerender(<StepTimeline status="completed" steps={doneSteps} summary="已完成 1 步" />);
    expect(screen.getByRole("button", { name: /已完成 1 步/ })).toHaveAttribute("aria-expanded", "false");

    const cancelled = closeRunningSteps(liveSteps, "cancelled");
    rerender(<StepTimeline status="cancelled" steps={cancelled} summary="已停止 1 步" />);
    const cancelBtn = screen.getByRole("button", { name: /^运行 cargo test/ });
    expect(within(cancelBtn).getByText("已中止")).toBeVisible();
    expect(within(cancelBtn.closest("li") as HTMLElement).queryByRole("alert")).toBeNull();
  });

  it("T-171 无 attempts 时不渲染重试记录；存在多次尝试时默认折叠，按步与过程视图均可展开查看明细", async () => {
    const user = userEvent.setup({ delay: null });

    const { rerender } = render(
      <StepTimeline
        steps={[{ id: "no-retry:0", stepIndex: 0, model: "gpt-5", durationMs: 400, toolCalls: [], attempts: [], status: "completed" }]}
        summary="已完成 1 步"
      />,
    );
    await user.click(screen.getByRole("button", { name: /^已完成 1 步/ }));
    expect(screen.queryByRole("button", { name: /^重试记录/ })).toBeNull();
    await user.click(screen.getByRole("button", { name: "切换为过程视图" }));
    expect(screen.queryByRole("button", { name: /^重试记录/ })).toBeNull();

    const longModel = "accounts/fireworks/models/deepseek-v3p1-very-long-identifier";
    const retriedStep: TimelineStep = {
      id: "retried:0",
      stepIndex: 0,
      model: longModel,
      durationMs: 2_100,
      text: "重试后成功返回",
      toolCalls: [],
      status: "completed",
      // 故意乱序输入，验证展示按 attemptIndex 递增排序且成功态不误标残字。
      attempts: [
        {
          attemptIndex: 2,
          model: longModel,
          status: "completed",
          durationMs: 1_200,
          firstTokenMs: 180,
          hadPartialOutput: true,
          createdAtMs: 3_000,
        },
        {
          attemptIndex: 0,
          model: longModel,
          status: "failed",
          errorCode: "stream_idle_timeout",
          errorMessage: "流式连接超时断开（token=[REDACTED]）",
          durationMs: 320,
          firstTokenMs: 80,
          hadPartialOutput: true,
          createdAtMs: 1_000,
        },
        {
          attemptIndex: 1,
          model: "gpt-5-mini",
          status: "cancelled",
          durationMs: 150,
          hadPartialOutput: false,
          createdAtMs: 2_000,
        },
      ],
    };

    rerender(
      <StepTimeline
        status="completed"
        steps={[retriedStep]}
        summary="已完成 1 步"
      />,
    );
    // 切回按步视图核对默认折叠与展开详情。
    await user.click(screen.getByRole("button", { name: "切换为按步查看" }));
    const stepToggle = screen.getByRole("button", { name: "重试记录 · 3 次尝试（1 次失败，1 次已取消）" });
    expect(stepToggle).toHaveAttribute("aria-expanded", "false");

    await user.click(stepToggle);
    expect(stepToggle).toHaveAttribute("aria-expanded", "true");
    const stepDetail = screen.getByRole("region", { name: "重试尝试明细" });
    const stepItems = within(within(stepDetail).getByRole("list", { name: "尝试时间轴" })).getAllByRole("listitem");
    expect(stepItems).toHaveLength(3);

    expect(stepItems[0]).toHaveTextContent("#1 失败");
    expect(stepItems[0]).toHaveTextContent(longModel);
    expect(stepItems[0]).toHaveTextContent("断流前有残字");
    expect(stepItems[0]).toHaveTextContent("首字 80ms");
    expect(stepItems[0]).toHaveTextContent("320ms");
    expect(stepItems[0]).toHaveTextContent("stream_idle_timeout · 流式连接超时断开（token=[REDACTED]）");
    expect(within(stepItems[0] as HTMLElement).getByTitle(longModel)).toBeVisible();

    expect(stepItems[1]).toHaveTextContent("#2 已取消");
    expect(stepItems[1]).toHaveTextContent("gpt-5-mini");
    expect(stepItems[1]).toHaveTextContent("150ms");
    expect(stepItems[1]).not.toHaveTextContent("断流前有残字");

    expect(stepItems[2]).toHaveTextContent("#3 成功");
    expect(stepItems[2]).toHaveTextContent("首字 180ms");
    expect(stepItems[2]).toHaveTextContent("1.2s");
    expect(stepItems[2]).not.toHaveTextContent("断流前有残字");

    // 切至过程视图后同样默认折叠并可展开查看尝试明细。
    await user.click(screen.getByRole("button", { name: "切换为过程视图" }));
    const processToggle = screen.getByRole("button", { name: "重试记录 · 3 次尝试（1 次失败，1 次已取消）" });
    expect(processToggle).toHaveAttribute("aria-expanded", "false");
    await user.click(processToggle);
    expect(processToggle).toHaveAttribute("aria-expanded", "true");
    const processDetail = screen.getByRole("region", { name: "重试尝试明细" });
    expect(processDetail).toHaveTextContent("#1 失败");
    expect(processDetail).toHaveTextContent("stream_idle_timeout · 流式连接超时断开（token=[REDACTED]）");
    expect(processDetail).toHaveTextContent("#3 成功");
  });
});
