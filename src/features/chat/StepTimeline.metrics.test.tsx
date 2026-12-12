import { act, fireEvent, render, screen, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { describe, expect, it, vi } from "vitest";

import type { TimelineStep } from "@/types/ui-chat";

import { StepTimeline } from "./timeline/StepTimeline";

describe("StepTimeline 指标微分组、Token 平滑、速率缓存与模型详情", () => {
  it("T-041 指标带 Token 与速率缩写：千级起按 k/M 显示并以 title 给出精确值，展开详情保留千分位原值", async () => {
    const bigStep: TimelineStep = {
      id: "big:step:0",
      stepIndex: 0,
      model: "claude-sonnet-4-5",
      durationMs: 2500,
      modelDurationMs: 2000,
      usage: { inputTokens: 123_456, outputTokens: 2_468, cacheReadTokens: 1_234_567 },
      thinkingText: "长上下文推理",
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

    const summaryTokens = document.querySelector('[data-token-scope="summary"]') as HTMLElement;
    const summaryInput = summaryTokens.querySelector('[data-token-direction="input"]') as HTMLElement;
    const summaryOutput = summaryTokens.querySelector('[data-token-direction="output"]') as HTMLElement;
    expect(summaryInput).toHaveTextContent("1.2M");
    expect(summaryInput).toHaveAttribute("title", "上行 1,234,567");
    expect(summaryOutput).toHaveTextContent("98.8k");
    expect(summaryOutput).toHaveAttribute("title", "下行 98,765");

    // 完成态外层默认收折，点开后单步直接展开。
    await userEvent.setup({ delay: null }).click(screen.getByRole("button", { name: /^已完成 1 步/ }));
    const stepTokens = document.querySelector('[data-token-scope="step"]') as HTMLElement;
    expect(stepTokens.querySelector('[data-token-direction="input"]')).toHaveTextContent("123k");
    // 千级起同样缩写，title 仍给精确值。
    expect(stepTokens.querySelector('[data-token-direction="output"]')).toHaveTextContent("2.5k");
    expect(stepTokens.querySelector('[data-token-direction="output"]')).toHaveAttribute("title", "下行 2,468");

    // 2,468 tok × 1000 / 2000ms = 1,234 tok/s，指标带缩写为 1.2k。
    const timing = document.querySelector('[data-step-metrics] [data-metric-group="timing"]') as HTMLElement;
    expect(timing).toHaveTextContent("1.2k tok/s");
    expect(timing.querySelector("[data-metric-rate]")).toHaveAttribute("title", "1234.0 tok/s");

    await userEvent.setup({ delay: null }).click(screen.getByRole("button", { name: /推理 长上下文推理/ }));
    const detail = screen.getByRole("region", { name: "推理与 Token 详情" });
    expect(detail).toHaveTextContent("上行123,456");
    expect(detail).toHaveTextContent("缓存读1,234,567");
    expect(detail).toHaveTextContent("速率1234.0 tok/s");
  });

  it("T-041 流中 Token 增长逐帧平滑过渡到真实值，不直接跳变", () => {
    const frames = new Map<number, FrameRequestCallback>();
    let nextId = 1;
    vi.spyOn(globalThis, "requestAnimationFrame").mockImplementation((callback) => {
      const id = nextId;
      nextId += 1;
      frames.set(id, callback);
      return id;
    });
    vi.spyOn(globalThis, "cancelAnimationFrame").mockImplementation((id) => {
      frames.delete(id);
    });
    function flush(timestampMs: number) {
      const callbacks = [...frames.values()];
      frames.clear();
      act(() => {
        for (const callback of callbacks) callback(timestampMs);
      });
    }
    const outputOf = () =>
      Number(
        (
          document.querySelector('[data-token-scope="step"] [data-token-direction="output"]')
            ?.textContent ?? ""
        ).replace(/[^\d]/g, ""),
      );

    const base: TimelineStep = {
      id: "s:step:0",
      stepIndex: 0,
      liveUsage: { inputTokens: 1200, outputTokens: 100 },
      text: "生成中",
      toolCalls: [],
      status: "running",
    };
    const { rerender } = render(
      <StepTimeline running status="streaming" steps={[base]} summary="正在生成" />,
    );
    fireEvent.click(screen.getByRole("button", { name: "切换为按步查看" }));
    expect(outputOf()).toBe(100);

    rerender(
      <StepTimeline
        running
        status="streaming"
        steps={[{ ...base, liveUsage: { inputTokens: 1200, outputTokens: 900 } }]}
        summary="正在生成"
      />,
    );
    // 变化当帧仍是旧值，随动画帧逐步逼近，最终精确落到 900。
    expect(outputOf()).toBe(100);
    flush(0);
    flush(120);
    const mid = outputOf();
    expect(mid).toBeGreaterThan(100);
    expect(mid).toBeLessThan(900);
    flush(1000);
    expect(outputOf()).toBe(900);
  });

  it("T-041 回合收口时进行中的 Token 过渡立即落定：权威用量与流中最后累计相同也不继续递增", () => {
    const frames = new Map<number, FrameRequestCallback>();
    let nextId = 1;
    vi.spyOn(globalThis, "requestAnimationFrame").mockImplementation((callback) => {
      const id = nextId;
      nextId += 1;
      frames.set(id, callback);
      return id;
    });
    vi.spyOn(globalThis, "cancelAnimationFrame").mockImplementation((id) => {
      frames.delete(id);
    });
    function flush(timestampMs: number) {
      const callbacks = [...frames.values()];
      frames.clear();
      act(() => {
        for (const callback of callbacks) callback(timestampMs);
      });
    }
    const outputOf = (scope: "summary" | "step") =>
      document.querySelector(`[data-token-scope="${scope}"] [data-token-direction="output"]`)?.textContent ?? "";

    const base: TimelineStep = {
      id: "f:step:0",
      stepIndex: 0,
      liveUsage: { inputTokens: 1200, outputTokens: 100 },
      text: "生成中",
      toolCalls: [],
      status: "running",
    };
    const { rerender } = render(
      <StepTimeline running status="streaming" steps={[base]} summary="正在生成" />,
    );
    fireEvent.click(screen.getByRole("button", { name: "切换为按步查看" }));
    rerender(
      <StepTimeline
        running
        status="streaming"
        steps={[{ ...base, liveUsage: { inputTokens: 1200, outputTokens: 900 } }]}
        summary="正在生成"
      />,
    );
    flush(0);
    flush(120);
    expect(Number(outputOf("step").replace(/[^\d]/g, ""))).toBeLessThan(900);
    expect(Number(outputOf("summary").replace(/[^\d]/g, ""))).toBeLessThan(900);

    // 收口：步与汇总的目标值仍为 900，不再推进动画帧也应同步显示精确终值。
    const settled: TimelineStep = { id: base.id, stepIndex: base.stepIndex, text: "生成中", toolCalls: [], status: "running" };
    rerender(
      <StepTimeline
        status="completed"
        steps={[
          {
            ...settled,
            usage: { inputTokens: 1200, outputTokens: 900 },
            durationMs: 700,
            status: "completed",
          },
        ]}
        summary="已完成 1 步"
        summaryUsage={{ inputTokens: 1200, outputTokens: 900 }}
      />,
    );
    expect(outputOf("step")).toBe("↓900");
    expect(outputOf("summary")).toBe("↓900");
    expect(frames.size).toBe(0);
  });

  it("T-038/T-040 双行结构化步头：超长模型名在首行独享横向空间仅截断自身，次行微分组对齐无挤压，展开详情渲染 <dl> 键值网格", async () => {
    const longModel = "accounts/fireworks/models/deepseek-v3p1-very-long-snapshot-identifier-20261206";
    const step: TimelineStep = {
      id: "r-metrics:step:0",
      stepIndex: 0,
      model: longModel,
      durationMs: 1850,
      firstTokenMs: 420,
      modelDurationMs: 1420,
      stopReason: { kind: "end_turn" },
      usage: {
        inputTokens: 1240,
        outputTokens: 100,
        cacheReadTokens: 800,
        cacheCreationTokens: 120,
        reasoningTokens: 45,
      },
      thinkingText: "先分析指标",
      toolCalls: [],
      status: "completed",
    };

    render(<StepTimeline status="completed" steps={[step]} summary="已完成 1 步" />);
    await userEvent.setup({ delay: null }).click(
      screen.getByRole("button", { name: "已完成 1 步 1.9s 100 tok/s ↑1.2k ↓100 缓存 65%" }),
    );

    const headerBtn = screen.getByRole("button", {
      name: `第 1 步 ${longModel} 1.9s 首字 420ms 100 tok/s ↑1.2k ↓100 缓存 65%`,
    });
    const modelNode = headerBtn.querySelector("[data-step-model]") as HTMLElement;
    const durationNode = headerBtn.querySelector("[data-step-duration]") as HTMLElement;
    const metricsNode = headerBtn.querySelector("[data-step-metrics]") as HTMLElement;
    const timingGroup = metricsNode.querySelector('[data-metric-group="timing"]') as HTMLElement;
    const tokenGroup = metricsNode.querySelector('[data-metric-group="tokens"]') as HTMLElement;
    // T-055：Token 组之后的缓存命中微分组，title 给出精确读写与上行。
    const cacheGroup = metricsNode.querySelector('[data-metric-group="cache"]') as HTMLElement;
    expect(cacheGroup).toHaveTextContent("缓存 65%");
    expect(cacheGroup).toHaveAttribute("title", "缓存命中 65%：缓存读 800 / 上行 1,240 · 缓存写 120");
    expect(tokenGroup.compareDocumentPosition(cacheGroup) & Node.DOCUMENT_POSITION_FOLLOWING).toBeTruthy();
    expect(modelNode).not.toBeNull();
    expect(modelNode).toHaveTextContent(longModel);
    expect(modelNode).toHaveAttribute("title", longModel);
    expect(durationNode).toHaveTextContent("1.9s");
    expect(timingGroup).toHaveTextContent("首字 420ms 100 tok/s");
    expect(tokenGroup).toHaveTextContent("↑1.2k ↓100");

    // 展开推理详情区：以 <dl> 键值网格分三段呈现模型名、计时与 Token 细分。
    await userEvent.setup({ delay: null }).click(screen.getByRole("button", { name: /推理 先分析指标/ }));
    const detail = screen.getByRole("region", { name: "推理与 Token 详情" });
    const identityDl = detail.querySelector('dl[data-usage-section="identity"]') as HTMLElement;
    const timingDl = detail.querySelector('dl[data-usage-section="timing"]') as HTMLElement;
    const tokensDl = detail.querySelector('dl[data-usage-section="tokens"]') as HTMLElement;
    expect(identityDl).toHaveTextContent(`模型${longModel}`);
    expect(timingDl).toHaveTextContent("首字420ms");
    expect(timingDl).toHaveTextContent("模型1.4s");
    expect(timingDl).toHaveTextContent("整步1.9s");
    expect(timingDl).toHaveTextContent("速率100.0 tok/s");
    expect(tokensDl).toHaveTextContent("上行1,240");
    expect(tokensDl).toHaveTextContent("下行100");
    expect(tokensDl).toHaveTextContent("缓存读800");
    expect(tokensDl).toHaveTextContent("缓存写120");
    expect(tokensDl).toHaveTextContent("缓存命中65%");
    expect(tokensDl).toHaveTextContent("推理45");
  });

  it("T-055 协议未上报缓存读时步头无缓存微分组、详情无缓存命中，真实 0 命中显示 0%", async () => {
    const base = {
      model: "gpt-5",
      durationMs: 900,
      firstTokenMs: 200,
      modelDurationMs: 800,
      stopReason: { kind: "end_turn" as const },
      thinkingText: "核对用量",
      toolCalls: [],
      status: "completed" as const,
    };
    const steps: TimelineStep[] = [
      { ...base, id: "r-cache:step:0", stepIndex: 0, usage: { inputTokens: 1200, outputTokens: 50 } },
      {
        ...base,
        id: "r-cache:step:1",
        stepIndex: 1,
        usage: { inputTokens: 1200, outputTokens: 50, cacheReadTokens: 0 },
      },
    ];
    render(<StepTimeline status="completed" steps={steps} summary="已完成 2 步" />);
    await userEvent.setup({ delay: null }).click(screen.getByRole("button", { name: /^已完成 2 步/ }));

    const step0 = document.querySelector('[data-timeline-step="r-cache:step:0"]') as HTMLElement;
    const step1 = document.querySelector('[data-timeline-step="r-cache:step:1"]') as HTMLElement;
    expect(step0.querySelector('[data-metric-group="tokens"]')).not.toBeNull();
    expect(step0.querySelector('[data-metric-group="cache"]')).toBeNull();
    expect(step0).not.toHaveTextContent("缓存命中");
    expect(step1.querySelector('[data-metric-group="cache"]')).toHaveTextContent("缓存 0%");
    // T-056：终态汇总条对真实 0 命中同样展示 0%，未上报步不稀释分母。
    const summaryCache = document.querySelector('[data-cache-scope="turn"]') as HTMLElement;
    expect(summaryCache).toHaveTextContent("缓存 0%");
    expect(summaryCache).toHaveAttribute("title", "本轮缓存命中 0%：缓存读 0 / 上行 1,200（统计 1 步）");
  });

  it("T-056 终态回合汇总条展示加权平均纯生成速率与本轮缓存命中率；运行态隐藏、终态显现", () => {
    const step0: TimelineStep = {
      id: "t56:step:0",
      stepIndex: 0,
      model: "claude-sonnet-4-5",
      durationMs: 1500,
      firstTokenMs: 420,
      modelDurationMs: 1420,
      usage: { inputTokens: 900, outputTokens: 200, cacheReadTokens: 420, cacheCreationTokens: 80 },
      toolCalls: [],
      status: "completed",
    };
    const step1Live: TimelineStep = {
      id: "t56:step:1",
      stepIndex: 1,
      model: "claude-sonnet-4-5",
      startedAtMs: 10_000,
      liveUsage: { inputTokens: 1500, cacheReadTokens: 1000 },
      toolCalls: [],
      status: "running",
    };

    // 运行态：即便前序步已有权威速率/缓存且当前步带 liveUsage，汇总条不展示平均速率与缓存命中率。
    const { rerender } = render(
      <StepTimeline running status="streaming" steps={[step0, step1Live]} summary="正在生成" />,
    );
    const liveHeader = document.querySelector("[data-timeline-header]") as HTMLElement;
    expect(liveHeader.querySelector('[data-metric-group="duration"]')?.children).toHaveLength(1);
    expect(liveHeader.querySelector('[data-rate-scope="turn"]')).toBeNull();
    expect(liveHeader.querySelector('[data-cache-scope="turn"]')).toBeNull();

    // 切入终态：汇总条同时展示总耗时、发丝竖线、加权平均纯生成速率（300 tok / 2000ms = 150 tok/s）与本轮缓存命中率（420/900 = 47%，第 2 步未上报不稀释）。
    const step1Done: TimelineStep = {
      id: "t56:step:1",
      stepIndex: 1,
      model: "claude-sonnet-4-5",
      durationMs: 1700,
      firstTokenMs: 300,
      modelDurationMs: 1300,
      usage: { inputTokens: 200, outputTokens: 100 },
      toolCalls: [],
      status: "completed",
    };
    rerender(<StepTimeline status="completed" steps={[step0, step1Done]} summary="已完成 2 步" />);

    const summaryBtn = screen.getByRole("button", {
      name: "已完成 2 步 3.2s 150 tok/s ↑1.1k ↓300 缓存 47%",
    });
    const durationGroup = summaryBtn.querySelector('[data-metric-group="duration"]') as HTMLElement;
    expect(durationGroup.querySelector("[data-summary-duration]")).toHaveTextContent("3.2s");
    // 总耗时、分隔竖线与平均速率三项齐备。
    expect(durationGroup.children).toHaveLength(3);
    const rateNode = durationGroup.querySelector('[data-rate-scope="turn"]') as HTMLElement;
    expect(rateNode).toHaveTextContent("150 tok/s");
    expect(rateNode).toHaveAttribute(
      "title",
      "本轮平均速率 150.0 tok/s：下行 300 / 纯生成 2.0s（统计 2 步）",
    );

    const tokenGroup = summaryBtn.querySelector('[data-token-scope="summary"]') as HTMLElement;
    const cacheGroup = summaryBtn.querySelector('[data-cache-scope="turn"]') as HTMLElement;
    expect(cacheGroup).toHaveTextContent("缓存 47%");
    expect(cacheGroup).toHaveAttribute(
      "title",
      "本轮缓存命中 47%：缓存读 420 / 上行 900 · 缓存写 80（统计 1 步）",
    );
    expect(tokenGroup.compareDocumentPosition(cacheGroup) & Node.DOCUMENT_POSITION_FOLLOWING).toBeTruthy();
  });

  it("T-056 终态仅有速率无整步耗时时不画多余分隔线；异常终态有已完成步照常展示、全无统计项则省略", () => {
    const rateOnlyStep: TimelineStep = {
      id: "t56-rate:step:0",
      stepIndex: 0,
      modelDurationMs: 1000,
      usage: { inputTokens: 100, outputTokens: 80 },
      toolCalls: [],
      status: "completed",
    };
    const { rerender } = render(
      <StepTimeline status="completed" steps={[rateOnlyStep]} summary="已完成 1 步" />,
    );
    const rateOnlyBtn = screen.getByRole("button", { name: "已完成 1 步 80.0 tok/s ↑100 ↓80" });
    const durationGroup = rateOnlyBtn.querySelector('[data-metric-group="duration"]') as HTMLElement;
    expect(durationGroup.querySelector("[data-summary-duration]")).toBeNull();
    expect(durationGroup.children).toHaveLength(1);
    expect(durationGroup.querySelector('[data-rate-scope="turn"]')).toHaveTextContent("80.0 tok/s");
    expect(rateOnlyBtn.querySelector('[data-cache-scope="turn"]')).toBeNull();

    // 异常终态（cancelled）：前序已完成步贡献速率与缓存，后序被中止空步不稀释。
    rerender(
      <StepTimeline
        status="cancelled"
        steps={[
          {
            id: "t56-cancel:step:0",
            stepIndex: 0,
            durationMs: 1200,
            firstTokenMs: 200,
            modelDurationMs: 1200,
            usage: { inputTokens: 1000, outputTokens: 64, cacheReadTokens: 600 },
            toolCalls: [],
            status: "completed",
          },
          { id: "t56-cancel:step:1", stepIndex: 1, toolCalls: [], status: "cancelled" },
        ]}
        summary="已停止 2 步"
      />,
    );
    const cancelledBtn = screen.getByRole("button", {
      name: "已停止 2 步 1.2s 64.0 tok/s ↑1.0k ↓64 缓存 60%",
    });
    expect(cancelledBtn.querySelector('[data-rate-scope="turn"]')).toHaveAttribute(
      "title",
      "本轮平均速率 64.0 tok/s：下行 64 / 纯生成 1.0s（统计 1 步）",
    );
    expect(cancelledBtn.querySelector('[data-cache-scope="turn"]')).toHaveAttribute(
      "title",
      "本轮缓存命中 60%：缓存读 600 / 上行 1,000（统计 1 步）",
    );

    // 异常终态（failed）全部步骤均无可统计数据：绝不虚构 0 tok/s 或 0%。
    rerender(
      <StepTimeline
        status="failed"
        steps={[{ id: "t56-fail:step:0", stepIndex: 0, durationMs: 50, error: "超时", toolCalls: [], status: "failed" }]}
        summary="未完成 1 步"
      />,
    );
    const failedBtn = screen.getByRole("button", { name: "未完成 1 步 50ms" });
    expect(failedBtn.querySelector('[data-metric-group="duration"]')?.children).toHaveLength(1);
    expect(failedBtn.querySelector('[data-rate-scope="turn"]')).toBeNull();
    expect(failedBtn.querySelector('[data-cache-scope="turn"]')).toBeNull();
  });

  it("T-038/T-040 ModelRow 展开模型步详情完整呈现停止原因与 <dl> 网格，空白 model 回退未知且极简步省略次行", async () => {
    const modelStep: TimelineStep = {
      id: "r-model:step:0",
      stepIndex: 0,
      model: "claude-sonnet-4-5-20250929",
      durationMs: 1400,
      firstTokenMs: 360,
      modelDurationMs: 1360,
      stopReason: { kind: "end_turn" },
      usage: {
        inputTokens: 1240,
        outputTokens: 100,
        cacheReadTokens: 600,
        cacheCreationTokens: 80,
        reasoningTokens: 20,
      },
      toolCalls: [],
      status: "completed",
    };
    const blankModelStep: TimelineStep = {
      id: "r-model:step:1",
      stepIndex: 1,
      model: "   ",
      durationMs: 500,
      stopReason: { kind: "other", value: "custom_stop" },
      toolCalls: [],
      status: "completed",
    };

    render(<StepTimeline status="completed" steps={[modelStep, blankModelStep]} summary="已完成 2 步" />);
    await userEvent.setup({ delay: null }).click(
      screen.getByRole("button", { name: "已完成 2 步 1.9s 100 tok/s ↑1.2k ↓100 缓存 48%" }),
    );

    // 第 1 步（有模型）：T-052 终态全步默认展开，直接点开“模型响应”核验三段 <dl> 细分。
    const step1Header = screen.getByRole("button", {
      name: "第 1 步 claude-sonnet-4-5-20250929 1.4s 首字 360ms 100 tok/s ↑1.2k ↓100 缓存 48%",
    });
    expect(step1Header).toHaveAttribute("aria-expanded", "true");
    const step1Item = step1Header.closest("[data-timeline-step]") as HTMLElement;
    const modelRowBtn1 = within(step1Item).getByRole("button", { name: "模型响应" });
    await userEvent.setup({ delay: null }).click(modelRowBtn1);
    const modelDetail1 = within(step1Item).getByRole("region", { name: "模型步详情" });
    const identity1 = modelDetail1.querySelector('dl[data-usage-section="identity"]') as HTMLElement;
    const timing1 = modelDetail1.querySelector('dl[data-usage-section="timing"]') as HTMLElement;
    const tokens1 = modelDetail1.querySelector('dl[data-usage-section="tokens"]') as HTMLElement;
    expect(within(identity1).getAllByText("模型")).toHaveLength(1);
    expect(identity1).toHaveTextContent("模型claude-sonnet-4-5-20250929");
    expect(identity1).toHaveTextContent("停止原因end_turn");
    expect(timing1).toHaveTextContent("首字360ms");
    expect(timing1).toHaveTextContent("模型1.4s");
    expect(timing1).toHaveTextContent("整步1.4s");
    expect(timing1).toHaveTextContent("速率100.0 tok/s");
    expect(tokens1).toHaveTextContent("上行1,240");
    expect(tokens1).toHaveTextContent("下行100");
    expect(tokens1).toHaveTextContent("缓存读600");
    expect(tokens1).toHaveTextContent("缓存写80");
    expect(tokens1).toHaveTextContent("缓存命中48%");
    expect(tokens1).toHaveTextContent("推理20");

    // 第 2 步（纯空白 model + 极简步无 TTFT/速率/Token）：默认展开且步头不渲染模型与次行；模型步详情回退“模型 未知”。
    const step2Header = screen.getByRole("button", { name: "第 2 步 500ms" });
    expect(step2Header).toHaveAttribute("aria-expanded", "true");
    expect(step2Header.querySelector("[data-step-model]")).toBeNull();
    expect(step2Header.querySelector("[data-step-metrics]")).toBeNull();
    const step2Item = step2Header.closest("[data-timeline-step]") as HTMLElement;
    await userEvent.setup({ delay: null }).click(within(step2Item).getByRole("button", { name: /^模型响应/ }));
    const modelDetail2 = within(step2Item).getByRole("region", { name: "模型步详情" });
    const identity2 = modelDetail2.querySelector('dl[data-usage-section="identity"]') as HTMLElement;
    const timing2 = modelDetail2.querySelector('dl[data-usage-section="timing"]') as HTMLElement;
    expect(within(identity2).getAllByText("模型")).toHaveLength(1);
    expect(identity2).toHaveTextContent("模型未知");
    expect(identity2).toHaveTextContent("停止原因other custom_stop");
    expect(timing2).toHaveTextContent("整步500ms");
    expect(modelDetail2.querySelector('dl[data-usage-section="tokens"]')).toBeNull();
  });

  it("UsageDetail 仅渲染真实已上报键：Anthropic 流首仅知上行与缓存读时不虚构下行 0", async () => {
    const partialStep: TimelineStep = {
      id: "r-partial:step:0",
      stepIndex: 0,
      model: "claude-sonnet-4-5-20250929",
      startedAtMs: 1000,
      liveUsage: { inputTokens: 1500, cacheReadTokens: 1000 },
      thinkingText: "先分析上下文",
      toolCalls: [],
      status: "running",
    };
    render(<StepTimeline running status="streaming" steps={[partialStep]} summary="正在思考" />);

    await userEvent.setup({ delay: null }).click(screen.getByRole("button", { name: "切换为按步查看" }));
    await userEvent.setup({ delay: null }).click(screen.getByRole("button", { name: /推理 先分析上下文/ }));
    const detail = screen.getByRole("region", { name: "推理与 Token 详情" });
    const tokensDl = detail.querySelector('dl[data-usage-section="tokens"]') as HTMLElement;
    expect(tokensDl).not.toBeNull();
    expect(tokensDl).toHaveTextContent("上行1,500");
    expect(tokensDl).toHaveTextContent("缓存读1,000");
    expect(tokensDl).not.toHaveTextContent("下行");
    expect(tokensDl).not.toHaveTextContent("推理");
    expect(tokensDl).not.toHaveTextContent("费用");
  });

  it("T-099 StepTimeline 汇总条、StepGroup 与 UsageDetail 正确展示单步/回合费用并在未定价时彻底省略", async () => {
    const pricedStep: TimelineStep = {
      id: "bill:step:0",
      stepIndex: 0,
      model: "claude-sonnet-4-5",
      durationMs: 500,
      modelDurationMs: 400,
      usage: { inputTokens: 200, outputTokens: 40 },
      stopReason: { kind: "tool_use" },
      costMicroUsd: 700,
      toolCalls: [],
      status: "completed",
    };
    const unpricedStep: TimelineStep = {
      id: "bill:step:1",
      stepIndex: 1,
      model: "custom-unpriced",
      durationMs: 300,
      usage: { inputTokens: 100, outputTokens: 20 },
      stopReason: { kind: "end_turn" },
      toolCalls: [],
      status: "completed",
    };

    render(
      <StepTimeline
        status="completed"
        steps={[pricedStep, unpricedStep]}
        summary="已完成 2 步"
      />,
    );

    const turnCost = document.querySelector('[data-metric-group="cost"][data-cost-scope="turn"]') as HTMLElement;
    expect(turnCost).not.toBeNull();
    expect(turnCost).toHaveTextContent("费用 < $0.001");
    expect(turnCost).toHaveAttribute(
      "title",
      "本回合累计费用 $0.0007（仅统计已定价步骤：已统计 1 步，另有 1 步未定价）",
    );

    await userEvent.setup({ delay: null }).click(screen.getByRole("button", { name: /^已完成 2 步/ }));
    const step0El = document.querySelector('[data-timeline-step="bill:step:0"]') as HTMLElement;
    const step1El = document.querySelector('[data-timeline-step="bill:step:1"]') as HTMLElement;

    const step0Cost = step0El.querySelector('[data-metric-group="cost"][data-cost-scope="step"]') as HTMLElement;
    expect(step0Cost).toHaveTextContent("费用 < $0.001");
    expect(step0Cost).toHaveAttribute("title", "本步费用 $0.0007");
    expect(step1El.querySelector('[data-metric-group="cost"]')).toBeNull();

    await userEvent.setup({ delay: null }).click(within(step0El).getByRole("button", { name: "模型响应" }));
    expect(within(step0El).getByRole("region", { name: "模型步详情" })).toHaveTextContent("费用$0.0007");

    await userEvent.setup({ delay: null }).click(within(step1El).getByRole("button", { name: "模型响应" }));
    expect(within(step1El).getByRole("region", { name: "模型步详情" })).not.toHaveTextContent("费用");
  });
});
