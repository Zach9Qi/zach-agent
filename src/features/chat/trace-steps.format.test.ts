// @vitest-environment node
import { describe, expect, it } from "vitest";

import type { TraceStepDto } from "@/types/ipc-chat";
import type { TimelineStep } from "@/types/ui-chat";

import {
  aggregateStepTokens,
  aggregateStepsCost,
  aggregateTurnTokens,
  computeLiveElapsedMs,
  computeTokensPerSecond,
  computeTurnLiveElapsedMs,
  computeTurnOutputRate,
  describeToolTarget,
  formatCompactRate,
  formatCompactTokenCount,
  formatStepCostTitle,
  formatStepStatusLabel,
  formatTokenCount,
  formatTokensPerSecond,
  formatToolOutput,
  formatTurnCostTitle,
  formatTurnRateTitle,
  sumStepUsages,
} from "./timeline/step-format";
import {
  describeRunningAction,
  isStepWaitingForFirstToken,
  resolveStreamingPhase,
} from "./timeline/step-projection";

describe("胶囊文案与格式化", () => {
  it("运行态胶囊对内置工具使用注册表文案，未知工具保持“正在执行 名称 目标”", () => {
    const running = (toolName: string, args: unknown): TimelineStep[] => [
      { id: "r", stepIndex: 0, toolCalls: [{ toolUseId: "t", toolName, arguments: args, status: "running" }], status: "running" },
    ];
    expect(describeRunningAction(running("exec", { command: "cargo test\n--all", cwd: "crates" }))).toBe(
      "正在运行 cargo test",
    );
    expect(describeRunningAction(running("read", { path: "src/main.tsx", offset: 5 }))).toBe(
      "正在读取 src/main.tsx",
    );
    expect(describeRunningAction(running("find", { path: "." }))).toBe("正在列出 工作区根目录");
    expect(describeRunningAction(running("grep", { pattern: "unwrap" }))).toBe("正在搜索 unwrap");
    expect(describeRunningAction(running("code_scan", { pattern: "unwrap" }))).toBe("正在执行 code_scan unwrap");
  });

  const steps: TraceStepDto[] = [
    {
      id: "a",
      stepIndex: 0,
      durationMs: 1500,
      usage: { inputTokens: 900, outputTokens: 300 },
      toolCalls: [],
      status: "completed",
    },
    {
      id: "b",
      stepIndex: 1,
      durationMs: 1700,
      usage: { inputTokens: 150, outputTokens: 50 },
      toolCalls: [],
      status: "completed",
    },
  ];

  it("终态状态前缀与回合 Token 聚合优先使用消息级用量，缺省按步累加", () => {
    expect(formatStepStatusLabel(steps, "completed")).toBe("已完成 2 步");
    expect(aggregateTurnTokens(steps, undefined, "completed")).toEqual({
      inputTokens: 1050,
      outputTokens: 350,
    });
    expect(aggregateTurnTokens(steps, { inputTokens: 1240, outputTokens: 340 }, "completed")).toEqual({
      inputTokens: 1240,
      outputTokens: 340,
    });
    expect(formatStepStatusLabel(steps, "cancelled")).toBe("已停止 2 步");
    expect(formatStepStatusLabel(steps, "failed")).toBe("未完成 2 步");
    expect(formatStepStatusLabel(steps, "max_steps_exceeded")).toBe("已达步数上限 2 步");
    expect(
      formatStepStatusLabel([{ id: "x:step", stepIndex: 0, toolCalls: [], status: "completed" }], undefined),
    ).toBe("已完成 1 步");
  });

  it("指标带 Token 缩写：千以下原样显示，千级起按 k/M 缩写并在进位边界升档", () => {
    expect(formatCompactTokenCount(0)).toBe("0");
    expect(formatCompactTokenCount(999)).toBe("999");
    // 999.6 四舍五入为 1,000，进入 k 档。
    expect(formatCompactTokenCount(999.6)).toBe("1.0k");
    expect(formatCompactTokenCount(1000)).toBe("1.0k");
    expect(formatCompactTokenCount(1240)).toBe("1.2k");
    expect(formatCompactTokenCount(1500)).toBe("1.5k");
    expect(formatCompactTokenCount(9999)).toBe("10.0k");
    expect(formatCompactTokenCount(9999.6)).toBe("10.0k");
    expect(formatCompactTokenCount(10_000)).toBe("10.0k");
    expect(formatCompactTokenCount(12_345)).toBe("12.3k");
    expect(formatCompactTokenCount(99_949)).toBe("99.9k");
    // 99,950 按一位小数会进位成 100.0k，须升档为整数 k。
    expect(formatCompactTokenCount(99_950)).toBe("100k");
    expect(formatCompactTokenCount(123_456)).toBe("123k");
    // 999,500 按整数 k 会进位成 1000k，须升档为 M。
    expect(formatCompactTokenCount(999_499)).toBe("999k");
    expect(formatCompactTokenCount(999_500)).toBe("1.0M");
    expect(formatCompactTokenCount(1_234_567)).toBe("1.2M");
    expect(formatCompactTokenCount(99_950_000)).toBe("100M");
    expect(formatCompactTokenCount(123_456_789)).toBe("123M");
    expect(formatCompactTokenCount(-5)).toBe("0");
  });

  it("指标带速率缩写：百以下一位小数，百级取整，千级按 k 缩写", () => {
    expect(formatCompactRate(0.05)).toBe("<0.1");
    expect(formatCompactRate(0.1)).toBe("0.1");
    expect(formatCompactRate(64.54)).toBe("64.5");
    expect(formatCompactRate(99.96)).toBe("100");
    expect(formatCompactRate(153.4)).toBe("153");
    expect(formatCompactRate(960)).toBe("960");
    expect(formatCompactRate(999.4)).toBe("999");
    expect(formatCompactRate(999.6)).toBe("1.0k");
    expect(formatCompactRate(1234)).toBe("1.2k");
  });

  it("千分位上下行 Token、输出速率与工具目标/出参格式化", () => {
    expect(formatTokenCount(0)).toBe("0");
    expect(formatTokenCount(999)).toBe("999");
    expect(formatTokenCount(1240)).toBe("1,240");
    expect(formatTokenCount(1234567)).toBe("1,234,567");
    expect(
      computeTokensPerSecond({
        firstTokenMs: 420,
        modelDurationMs: 1420,
        usage: { inputTokens: 1000, outputTokens: 100 },
      }),
    ).toBeCloseTo(100, 5);
    // 单帧响应 firstTokenMs === modelDurationMs 回落使用 modelDurationMs，不除零。
    expect(
      computeTokensPerSecond({
        firstTokenMs: 500,
        modelDurationMs: 500,
        usage: { inputTokens: 80, outputTokens: 20 },
      }),
    ).toBeCloseTo(40, 5);
    // 缺 firstTokenMs 时按 modelDurationMs 计算；零输出或零耗时/缺失返回 null。
    expect(
      computeTokensPerSecond({
        modelDurationMs: 2000,
        usage: { inputTokens: 50, outputTokens: 50 },
      }),
    ).toBeCloseTo(25, 5);
    expect(
      computeTokensPerSecond({
        firstTokenMs: 100,
        modelDurationMs: 500,
        usage: { inputTokens: 50, outputTokens: 0 },
      }),
    ).toBeNull();
    expect(
      computeTokensPerSecond({
        modelDurationMs: 0,
        usage: { inputTokens: 50, outputTokens: 10 },
      }),
    ).toBeNull();
    expect(computeTokensPerSecond({ usage: { inputTokens: 50, outputTokens: 10 } })).toBeNull();
    expect(formatTokensPerSecond(0.04)).toBe("<0.1 tok/s");
    expect(formatTokensPerSecond(64.54)).toBe("64.5 tok/s");
    expect(formatTokensPerSecond(120)).toBe("120.0 tok/s");
  });

  it("T-056 computeTurnOutputRate / formatTurnRateTitle：加权纯生成速率与单步口径一致，未上报/零输出不稀释", () => {
    // 单步回合与单步 computeTokensPerSecond 严格一致。
    const singleStep = {
      firstTokenMs: 420,
      modelDurationMs: 1420,
      usage: { inputTokens: 900, outputTokens: 200 },
    };
    const singleRate = computeTurnOutputRate([singleStep]);
    expect(singleRate).toEqual({ rate: 200, outputTokens: 200, decodeMs: 1000, steps: 1 });
    expect(singleRate?.rate).toBeCloseTo(computeTokensPerSecond(singleStep) as number, 5);

    // 多步不均匀时长按总下行 / 总纯生成耗时加权（1000 / 9.2s ≈ 108.7 tok/s），而非各步算术平均（300 tok/s）。
    const weighted = computeTurnOutputRate([
      { modelDurationMs: 9000, usage: { inputTokens: 1000, outputTokens: 900 } },
      { modelDurationMs: 200, usage: { inputTokens: 1000, outputTokens: 100 } },
    ]);
    expect(weighted?.outputTokens).toBe(1000);
    expect(weighted?.decodeMs).toBe(9200);
    expect(weighted?.steps).toBe(2);
    expect(weighted?.rate).toBeCloseTo((1000 * 1000) / 9200, 5);
    expect(weighted && formatTurnRateTitle(weighted)).toBe(
      "本轮平均速率 108.7 tok/s：下行 1,000 / 纯生成 9.2s（统计 2 步）",
    );

    // 混入单帧回落（firstTokenMs === modelDurationMs）、缺 modelDurationMs、0 输出与失败无 usage 步骤：不可计算步不进分母。
    const mixed = computeTurnOutputRate([
      { firstTokenMs: 420, modelDurationMs: 1420, usage: { inputTokens: 900, outputTokens: 200 } },
      { firstTokenMs: 500, modelDurationMs: 500, usage: { inputTokens: 200, outputTokens: 20 } },
      { firstTokenMs: 600, modelDurationMs: 500, usage: { inputTokens: 200, outputTokens: 80 } },
      { modelDurationMs: 800, usage: { inputTokens: 50, outputTokens: 0 } },
      { usage: { inputTokens: 50, outputTokens: 50 } },
      {},
    ]);
    expect(mixed).toEqual({ rate: 150, outputTokens: 300, decodeMs: 2000, steps: 3 });
    expect(mixed && formatTurnRateTitle(mixed)).toBe(
      "本轮平均速率 150.0 tok/s：下行 300 / 纯生成 2.0s（统计 3 步）",
    );

    // 极低速率（<0.1 tok/s）与纯生成毫秒级格式。
    const slow = computeTurnOutputRate([
      { modelDurationMs: 25_000, usage: { inputTokens: 10, outputTokens: 1 } },
    ]);
    expect(slow && formatTurnRateTitle(slow)).toBe(
      "本轮平均速率 <0.1 tok/s：下行 1 / 纯生成 25.0s（统计 1 步）",
    );
    const fast = computeTurnOutputRate([
      { firstTokenMs: 100, modelDurationMs: 600, usage: { inputTokens: 10, outputTokens: 50 } },
    ]);
    expect(fast && formatTurnRateTitle(fast)).toBe(
      "本轮平均速率 100.0 tok/s：下行 50 / 纯生成 500ms（统计 1 步）",
    );
    const longDecode = computeTurnOutputRate([
      { modelDurationMs: 125_000, usage: { inputTokens: 1000, outputTokens: 6_250 } },
    ]);
    expect(longDecode && formatTurnRateTitle(longDecode)).toBe(
      "本轮平均速率 50.0 tok/s：下行 6,250 / 纯生成 2m 05s（统计 1 步）",
    );

    // 空列表或全部不可计算返回 null，绝不虚构 0 tok/s。
    expect(computeTurnOutputRate([])).toBeNull();
    expect(
      computeTurnOutputRate([
        { modelDurationMs: 0, usage: { inputTokens: 10, outputTokens: 10 } },
        { modelDurationMs: 500, usage: { inputTokens: 10, outputTokens: 0 } },
        {},
      ]),
    ).toBeNull();
  });

  it("sumStepUsages、describeToolTarget 与 formatToolOutput", () => {
    expect(
      sumStepUsages([
        { usage: { inputTokens: 100, outputTokens: 50, cacheReadTokens: 20 } },
        {},
        { usage: { inputTokens: 200, outputTokens: 80, cacheReadTokens: 30, reasoningTokens: 40 } },
      ]),
    ).toEqual({
      inputTokens: 300,
      outputTokens: 130,
      cacheReadTokens: 50,
      reasoningTokens: 40,
    });
    expect(sumStepUsages([{}])).toBeUndefined();
    expect(describeToolTarget({ api_key: "[REDACTED]", path: "README.md" })).toBe("README.md");
    expect(describeToolTarget(["x"])).toBe("");
    expect(describeToolTarget(null)).toBe("");
    expect(
      formatToolOutput({
        content: [
          { type: "text", text: "TOKEN=[REDACTED]" },
          { type: "image", source: { type: "url", url: "https://[REDACTED]@img.example.com/a.png" } },
          {
            type: "image_ref",
            imageRef: {
              kind: "local_file",
              displayPath: "shot.png",
              mediaType: "image/png",
              width: 800,
              height: 600,
              byteSize: 2048,
            },
          },
          {
            type: "image_ref",
            imageRef: {
              kind: "attachment",
              attachmentId: "tool-att-1",
              mediaType: "image/webp",
              width: 640,
              height: 480,
              byteSize: 1024,
              sourceLabel: "browser:shot",
            },
          },
        ],
        isError: true,
      }),
    ).toBe(
      "TOKEN=[REDACTED]\n[图片] https://[REDACTED]@img.example.com/a.png\n[图片] shot.png (image/png, 800×600)\n[图片] browser:shot (image/webp, 640×480)",
    );
  });
});

describe("T-040 实时计时纯函数、真实 Token 聚合与 5 阶段流式文案", () => {
  it("computeLiveElapsedMs 与 computeTurnLiveElapsedMs 扣除审批等待且缺 startedAtMs 不虚构 0.0s", () => {
    // 缺失 startedAtMs 返回 undefined，绝不虚构 0.0s。
    expect(computeLiveElapsedMs({}, 5000)).toBeUndefined();
    // 正常运行、审批暂停与审批恢复后扣除 excludedWaitMs。
    expect(computeLiveElapsedMs({ startedAtMs: 1000 }, 1400)).toBe(400);
    expect(computeLiveElapsedMs({ startedAtMs: 1000, pausedAtMs: 1400 }, 6400)).toBe(400);
    expect(computeLiveElapsedMs({ startedAtMs: 1000, excludedWaitMs: 5000 }, 6400)).toBe(400);
    expect(computeLiveElapsedMs({ startedAtMs: 1000, excludedWaitMs: 9000 }, 2000)).toBe(0);

    // 回合总耗时：已完成步权威 durationMs + 运行步实时耗时；全部无计时基准时返回 undefined。
    const untimed: TimelineStep[] = [{ id: "r:step:0", stepIndex: 0, toolCalls: [], status: "running" }];
    expect(computeTurnLiveElapsedMs(untimed, 5000)).toBeUndefined();

    const mixed: TimelineStep[] = [
      { id: "r:step:0", stepIndex: 0, durationMs: 1200, toolCalls: [], status: "completed" },
      {
        id: "r:step:1",
        stepIndex: 1,
        startedAtMs: 2200,
        excludedWaitMs: 5000,
        toolCalls: [],
        status: "running",
      },
    ];
    expect(computeTurnLiveElapsedMs(mixed, 7600)).toBe(1600);
  });

  it("aggregateStepTokens 与 aggregateTurnTokens 严禁仅知上行时虚构 ↓0 且忽略未收敛全零终态", () => {
    // 1. Anthropic message_start 仅含 inputTokens：绝不虚构 ↓0。
    const anthropicStart: TimelineStep = {
      id: "r:step:0",
      stepIndex: 0,
      liveUsage: { inputTokens: 1500, cacheReadTokens: 1000 },
      toolCalls: [],
      status: "running",
    };
    expect(aggregateStepTokens(anthropicStart)).toEqual({ inputTokens: 1500 });

    // 2. 流式多步：第 1 步已收敛权威 usage，第 2 步仅知 liveUsage.inputTokens -> 累计两步上行 + 仅第 1 步下行。
    const step0Done: TimelineStep = {
      id: "r:step:0",
      stepIndex: 0,
      durationMs: 1000,
      usage: { inputTokens: 800, outputTokens: 120 },
      toolCalls: [],
      status: "completed",
    };
    const step1Live: TimelineStep = {
      id: "r:step:1",
      stepIndex: 1,
      liveUsage: { inputTokens: 1500 },
      toolCalls: [],
      status: "running",
    };
    expect(aggregateTurnTokens([step0Done, step1Live], undefined, "streaming")).toEqual({
      inputTokens: 2300,
      outputTokens: 120,
    });
    expect(aggregateTurnTokens([anthropicStart], undefined, "streaming")).toEqual({
      inputTokens: 1500,
    });

    // 3. 流中途取消/失败：所有步均无权威 usage 且 RunFinished 传回全零 0/0 -> 返回 undefined。
    const cancelledNoUsage: TimelineStep[] = [
      { id: "r:step:0", stepIndex: 0, toolCalls: [], status: "cancelled" },
    ];
    expect(
      aggregateTurnTokens(cancelledNoUsage, { inputTokens: 0, outputTokens: 0 }, "cancelled"),
    ).toBeUndefined();
    expect(formatStepStatusLabel(cancelledNoUsage, "cancelled")).toBe("已停止 1 步");

    // 4. 终态存在权威 step.usage 或非零 messageUsage 时正常输出。
    expect(
      aggregateTurnTokens([step0Done], { inputTokens: 800, outputTokens: 120 }, "completed"),
    ).toEqual({ inputTokens: 800, outputTokens: 120 });
    expect(
      aggregateTurnTokens(cancelledNoUsage, { inputTokens: 9, outputTokens: 1 }, "cancelled"),
    ).toEqual({ inputTokens: 9, outputTokens: 1 });
    expect(formatStepStatusLabel([step0Done], "completed")).toBe("已完成 1 步");
    expect(formatStepStatusLabel([step0Done], "cancelled")).toBe("已停止 1 步");
    expect(formatStepStatusLabel([step0Done], "failed")).toBe("未完成 1 步");
    expect(formatStepStatusLabel([step0Done], "max_steps_exceeded")).toBe("已达步数上限 1 步");
  });

  it("isStepWaitingForFirstToken 严守全部负向守卫（缺 startedAtMs/已锁首字/模型已结束/已有正文思考加密思考或工具）", () => {
    const base: TimelineStep = {
      id: "r:step:0",
      stepIndex: 0,
      startedAtMs: 1000,
      toolCalls: [],
      status: "running",
    };
    expect(isStepWaitingForFirstToken(base)).toBe(true);
    expect(isStepWaitingForFirstToken({ ...base, status: "completed" })).toBe(false);
    expect(
      isStepWaitingForFirstToken({ id: "r:step:0", stepIndex: 0, toolCalls: [], status: "running" }),
    ).toBe(false);
    expect(isStepWaitingForFirstToken({ ...base, firstTokenMs: 250 })).toBe(false);
    expect(isStepWaitingForFirstToken({ ...base, modelDurationMs: 600 })).toBe(false);
    expect(isStepWaitingForFirstToken({ ...base, thinkingText: "想" })).toBe(false);
    expect(isStepWaitingForFirstToken({ ...base, hasRedactedThinking: true })).toBe(false);
    expect(isStepWaitingForFirstToken({ ...base, text: "答" })).toBe(false);
    expect(
      isStepWaitingForFirstToken({
        ...base,
        toolCalls: [{ toolUseId: "t1", toolName: "read", arguments: { path: "a.rs" }, status: "running" }],
      }),
    ).toBe(false);
  });

  it("resolveStreamingPhase 严格按 5 阶段优先级推导（审批 > 工具 > 等待模型响应 > 思考 > 生成）", () => {
    const runningToolStep: TimelineStep = {
      id: "r:step:0",
      stepIndex: 0,
      startedAtMs: 1000,
      toolCalls: [
        { toolUseId: "t1", toolName: "exec", arguments: { command: "cargo test" }, status: "running" },
      ],
      status: "running",
    };

    // 1. 待审批最高优先级，即使同时存在运行工具/正文。
    expect(
      resolveStreamingPhase({ content: "已有正文", isThinking: true, steps: [runningToolStep] }, true),
    ).toBe("等待审批");

    // 2. 运行中工具动作。
    expect(
      resolveStreamingPhase({ content: "", isThinking: false, steps: [runningToolStep] }, false),
    ).toBe("正在运行 cargo test");

    // 3. 等待模型响应（无步骤空内容，或最新步处于 running 且尚未产生任何内容/工具/首字）。
    expect(resolveStreamingPhase({ content: "", isThinking: false, steps: [] }, false)).toBe("等待模型响应");
    expect(
      resolveStreamingPhase(
        {
          content: "",
          isThinking: false,
          steps: [{ id: "r:step:0", stepIndex: 0, startedAtMs: 1000, toolCalls: [], status: "running" }],
        },
        false,
      ),
    ).toBe("等待模型响应");

    // 4. 正在思考（无步骤 isThinking，或最新步含 thinkingText / hasRedactedThinking 且无正文）。
    expect(resolveStreamingPhase({ content: "", isThinking: true, steps: [] }, false)).toBe("正在思考");
    expect(
      resolveStreamingPhase(
        {
          content: "",
          isThinking: false,
          steps: [
            {
              id: "r:step:0",
              stepIndex: 0,
              startedAtMs: 1000,
              hasRedactedThinking: true,
              toolCalls: [],
              status: "running",
            },
          ],
        },
        false,
      ),
    ).toBe("正在思考");

    // 5. 正在生成（已锁首字或已出正文）。
    expect(resolveStreamingPhase({ content: "你好", isThinking: false, steps: [] }, false)).toBe("正在生成");
    expect(
      resolveStreamingPhase(
        {
          content: "",
          isThinking: false,
          steps: [
            {
              id: "r:step:0",
              stepIndex: 0,
              startedAtMs: 1000,
              firstTokenMs: 320,
              text: "你好",
              toolCalls: [],
              status: "running",
            },
          ],
        },
        false,
      ),
    ).toBe("正在生成");
  });

  it("T-040 多步含中间正文后进入后续步思考（thinkingText / redacted_thinking）仍判定为正在思考", () => {
    const step0WithText: TimelineStep = {
      id: "r:step:0",
      stepIndex: 0,
      text: "先查看配置文件",
      toolCalls: [
        { toolUseId: "t0", toolName: "read", arguments: { path: "Cargo.toml" }, status: "completed" },
      ],
      status: "completed",
    };

    // 第 1 步已产出中间正文使 message.content 非空，第 2 步运行中仅收到 thinking_delta：必须判定为“正在思考”。
    expect(
      resolveStreamingPhase(
        {
          content: "先查看配置文件",
          isThinking: true,
          steps: [
            step0WithText,
            {
              id: "r:step:1",
              stepIndex: 1,
              startedAtMs: 2000,
              thinkingText: "分析依赖版本",
              toolCalls: [],
              status: "running",
            },
          ],
        },
        false,
      ),
    ).toBe("正在思考");

    // 第 2 步仅收到 redacted_thinking 且尚未产出正文：同样必须判定为“正在思考”。
    expect(
      resolveStreamingPhase(
        {
          content: "先查看配置文件",
          isThinking: false,
          steps: [
            step0WithText,
            {
              id: "r:step:1",
              stepIndex: 1,
              startedAtMs: 2000,
              hasRedactedThinking: true,
              toolCalls: [],
              status: "running",
            },
          ],
        },
        false,
      ),
    ).toBe("正在思考");

    // 第 2 步开始产出正文后立即切回“正在生成”（即使随后继续收到 thinking_delta）。
    expect(
      resolveStreamingPhase(
        {
          content: "先查看配置文件\n\n核对完毕",
          isThinking: true,
          steps: [
            step0WithText,
            {
              id: "r:step:1",
              stepIndex: 1,
              startedAtMs: 2000,
              thinkingText: "补充核验",
              text: "核对完毕",
              toolCalls: [],
              status: "running",
            },
          ],
        },
        false,
      ),
    ).toBe("正在生成");
  });

  it("aggregateStepsCost 与标题格式化区分免费 $0、未知省略与混合未定价步骤", () => {
    expect(aggregateStepsCost([])).toBeUndefined();
    expect(
      aggregateStepsCost([
        { stopReason: { kind: "end_turn" }, usage: { inputTokens: 100, outputTokens: 20 } },
      ]),
    ).toBeUndefined();

    const free = aggregateStepsCost([{ costMicroUsd: 0, stopReason: { kind: "end_turn" } }]);
    expect(free).toEqual({ totalMicroUsd: 0, pricedSteps: 1, unpricedSteps: 0 });
    expect(formatStepCostTitle(700)).toBe("本步费用 $0.0007");
    expect(free && formatTurnCostTitle(free)).toBe("本回合累计费用 $0（统计 1 步）");

    const mixed = aggregateStepsCost([
      { costMicroUsd: 700, stopReason: { kind: "tool_use" }, usage: { inputTokens: 200, outputTokens: 40 } },
      { stopReason: { kind: "end_turn" }, usage: { inputTokens: 50, outputTokens: 10 } },
      { usage: { inputTokens: 0, outputTokens: 0 } },
    ]);
    expect(mixed).toEqual({ totalMicroUsd: 700, pricedSteps: 1, unpricedSteps: 1 });
    expect(mixed && formatTurnCostTitle(mixed)).toBe(
      "本回合累计费用 $0.0007（仅统计已定价步骤：已统计 1 步，另有 1 步未定价）",
    );
  });
});
