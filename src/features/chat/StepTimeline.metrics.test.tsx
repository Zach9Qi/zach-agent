import { afterEach, describe, expect, it, vi } from "vitest";
import { act, fireEvent, render, screen, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";

import type { TimelineStep } from "@/types/ui-chat";

import { StepTimeline } from "./timeline/StepTimeline";

function mockRaf() {
  const frames = new Map<number, FrameRequestCallback>();
  let nextId = 1;
  vi.spyOn(window, "requestAnimationFrame").mockImplementation((cb) => {
    const id = nextId++;
    frames.set(id, cb);
    return id;
  });
  vi.spyOn(window, "cancelAnimationFrame").mockImplementation((id) => {
    frames.delete(id);
  });
  return {
    frames,
    flush(timestampMs: number) {
      const callbacks = [...frames.values()];
      frames.clear();
      for (const cb of callbacks) cb(timestampMs);
    },
  };
}

describe("StepTimeline Token/速率/缓存/费用指标与 rAF 平滑过渡", () => {
  afterEach(() => {
    vi.restoreAllMocks();
  });

  it("T-041 指标带缩写、精确 title 悬停提示与展开 <dl> 键值网格保持一致", async () => {
    const user = userEvent.setup({ delay: null });
    const bigStep: TimelineStep = {
      id: "r-big:step:0",
      stepIndex: 0,
      model: "claude-sonnet-4-5",
      durationMs: 2000,
      modelDurationMs: 2000,
      usage: { inputTokens: 123_456, outputTokens: 2468 },
      thinkingText: "先核对大数据指标",
      toolCalls: [],
      status: "completed",
    };

    render(
      <StepTimeline
        status="completed"
        steps={[bigStep]}
        summary="已完成 1 步"
        summaryUsage={{ inputTokens: 1_234_567, outputTokens: 98_765 }}
      />,
    );

    const capsule = screen.getByRole("button", { name: "已完成 1 步 2.0s 1.2k tok/s ↑1.2M ↓98.8k" });
    expect(within(capsule).getByTitle("上行 1,234,567")).toHaveTextContent("1.2M");
    expect(within(capsule).getByTitle("下行 98,765")).toHaveTextContent("98.8k");

    await user.click(capsule);
    const stepHeader = screen.getByRole("button", {
      name: "第 1 步 claude-sonnet-4-5 2.0s 1.2k tok/s ↑123k ↓2.5k",
    });
    expect(within(stepHeader).getByTitle("下行 2,468")).toHaveTextContent("2.5k");
    expect(within(stepHeader).getByTitle("1234.0 tok/s")).toHaveTextContent("1.2k tok/s");

    await user.click(screen.getByRole("button", { name: /推理 先核对大数据指标/ }));
    const detail = screen.getByRole("region", { name: "推理与 Token 详情" });
    expect(detail).toHaveTextContent("上行123,456");
    expect(detail).toHaveTextContent("下行2,468");
  });

  it("T-041 流中 Token 逐帧平滑过渡，收口或卸载时立即落定并清理动画帧", () => {
    const { frames, flush } = mockRaf();
    const base: TimelineStep = {
      id: "s:step:0",
      stepIndex: 0,
      liveUsage: { inputTokens: 1200, outputTokens: 100 },
      text: "生成中",
      toolCalls: [],
      status: "running",
    };

    const { rerender } = render(<StepTimeline running status="streaming" steps={[base]} summary="正在生成" />);
    fireEvent.click(screen.getByRole("button", { name: "切换为按步查看" }));

    const outputOf = (mode: "summary" | "step") => {
      const target =
        mode === "summary"
          ? screen.getByRole("status")
          : screen.getByRole("button", { name: /^第 1 步/ });
      const m = target.textContent?.match(/↓(\d+)/);
      return Number(m?.[1] ?? "0");
    };

    expect(outputOf("step")).toBe(100);
    rerender(
      <StepTimeline
        running
        status="streaming"
        steps={[{ ...base, liveUsage: { inputTokens: 1200, outputTokens: 900 } }]}
        summary="正在生成"
      />,
    );
    act(() => {
      flush(0);
      flush(120);
    });
    const mid = outputOf("step");
    expect(mid).toBeGreaterThan(100);
    expect(mid).toBeLessThan(900);
    expect(outputOf("summary")).toBeLessThan(900);

    // 权威终态即使目标值仍为 900 也必须同步落定，且不再残留 requestAnimationFrame。
    rerender(
      <StepTimeline
        status="completed"
        steps={[{ ...base, usage: { inputTokens: 1200, outputTokens: 900 }, durationMs: 700, status: "completed" }]}
        summary="已完成 1 步"
        summaryUsage={{ inputTokens: 1200, outputTokens: 900 }}
      />,
    );
    expect(frames.size).toBe(0);
    expect(screen.getByRole("button", { name: /已完成 1 步/ })).toHaveTextContent("↓900");
    fireEvent.click(screen.getByRole("button", { name: /已完成 1 步/ }));
    expect(outputOf("step")).toBe(900);
  });

  it("T-055/T-056/T-099 终态汇总与步头展示速率/缓存/费用微分组，运行态隐藏回合均值，未上报/未定价彻底省略", async () => {
    const user = userEvent.setup({ delay: null });
    const longModel = "accounts/fireworks/models/deepseek-v3p1-very-long-snapshot-identifier-20261206";
    const s0: TimelineStep = {
      id: "m:step:0",
      stepIndex: 0,
      model: longModel,
      durationMs: 1500,
      firstTokenMs: 420,
      modelDurationMs: 1420,
      stopReason: { kind: "end_turn" },
      usage: { inputTokens: 900, outputTokens: 200, cacheReadTokens: 420, cacheCreationTokens: 80, reasoningTokens: 45 },
      costMicroUsd: 700,
      thinkingText: "先分析指标",
      toolCalls: [],
      status: "completed",
    };
    const s1Live: TimelineStep = {
      id: "m:step:1",
      stepIndex: 1,
      model: "custom-unpriced",
      startedAtMs: 10_000,
      liveUsage: { inputTokens: 1500, cacheReadTokens: 1000 },
      thinkingText: "流首部分用量",
      toolCalls: [],
      status: "running",
    };

    const { rerender } = render(
      <StepTimeline running status="streaming" steps={[s0, s1Live]} summary="正在生成" />,
    );
    const liveStatus = screen.getByRole("status");
    expect(liveStatus).not.toHaveTextContent("tok/s");
    expect(liveStatus).not.toHaveTextContent("缓存");

    // 切入按步查看：流首仅知上行与缓存读时详情不虚构 ↓0 或费用。
    await user.click(screen.getByRole("button", { name: "切换为按步查看" }));
    await user.click(screen.getByRole("button", { name: /推理 流首部分用量/ }));
    const liveDetail = screen.getByRole("region", { name: "推理与 Token 详情" });
    expect(liveDetail).toHaveTextContent("上行1,500");
    expect(liveDetail).toHaveTextContent("缓存读1,000");
    expect(liveDetail).not.toHaveTextContent("下行");
    expect(liveDetail).not.toHaveTextContent("费用");

    const s1Done: TimelineStep = {
      id: "m:step:1",
      stepIndex: 1,
      model: "   ",
      durationMs: 1700,
      firstTokenMs: 300,
      modelDurationMs: 1300,
      stopReason: { kind: "other", value: "custom_stop" },
      usage: { inputTokens: 200, outputTokens: 100 },
      toolCalls: [],
      status: "completed",
    };
    rerender(<StepTimeline status="completed" steps={[s0, s1Done]} summary="已完成 2 步" />);

    const summaryBtn = screen.getByRole("button", {
      name: "已完成 2 步 3.2s 150 tok/s ↑1.1k ↓300 缓存 47% 费用 < $0.001",
    });
    expect(within(summaryBtn).getByTitle("本轮平均速率 150.0 tok/s：下行 300 / 纯生成 2.0s（统计 2 步）")).toHaveTextContent("150 tok/s");
    expect(within(summaryBtn).getByTitle("本轮缓存命中 47%：缓存读 420 / 上行 900 · 缓存写 80（统计 1 步）")).toHaveTextContent("缓存 47%");
    expect(within(summaryBtn).getByTitle("本回合累计费用 $0.0007（仅统计已定价步骤：已统计 1 步，另有 1 步未定价）")).toHaveTextContent("费用 < $0.001");

    await user.click(summaryBtn);
    const step1Header = screen.getByRole("button", {
      name: `第 1 步 ${longModel} 1.5s 首字 420ms 200 tok/s ↑900 ↓200 缓存 47% 费用 < $0.001`,
    });
    expect(within(step1Header).getByTitle(longModel)).toBeInTheDocument();
    expect(within(step1Header).getByTitle("本步费用 $0.0007")).toHaveTextContent("费用 < $0.001");

    const step2Header = screen.getByRole("button", { name: /^第 2 步 1\.7s 首字 300ms 100 tok\/s ↑200 ↓100$/ });
    expect(step2Header).not.toHaveTextContent("缓存");
    expect(step2Header).not.toHaveTextContent("费用");

    // 推理与模型步详情：核验三段 <dl>，空白 model 回退“未知”。
    await user.click(screen.getByRole("button", { name: /推理 先分析指标/ }));
    const reasonDetail = screen.getByRole("region", { name: "推理与 Token 详情" });
    expect(reasonDetail.querySelectorAll("dl")).toHaveLength(3);
    expect(reasonDetail).toHaveTextContent("缓存命中47%");
    expect(reasonDetail).toHaveTextContent("推理45");
    expect(reasonDetail).toHaveTextContent("费用$0.0007");

    await user.click(screen.getByRole("button", { name: "模型响应" }));
    const modelDetails = screen.getAllByRole("region", { name: "模型步详情" });
    expect(modelDetails[0]).toHaveTextContent("模型未知");
    expect(modelDetails[0]).toHaveTextContent("停止原因other custom_stop");
    expect(modelDetails[0]).not.toHaveTextContent("费用");
  });
});
