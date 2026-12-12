// @vitest-environment node
import { describe, expect, it } from "vitest";

import type { ApprovalCardItem, TimelineStep } from "@/types/ui-chat";

import {
  buildProcessBlocks,
  formatEditDiffStats,
  formatExplorationSummary,
  formatFoldedPrefixSummary,
  MIN_FOLDED_PREFIX_BLOCKS,
  RECENT_VISIBLE_BLOCKS,
  splitProcessBlocksForFolding,
} from "./timeline/process-projection";

function makeReadStep(id: string, stepIndex: number, paths: string[], extra?: Partial<TimelineStep>): TimelineStep {
  return {
    id,
    stepIndex,
    toolCalls: paths.map((path, idx) => ({
      toolUseId: `${id}:read:${idx}`,
      toolName: "read",
      arguments: { path },
      output: { content: [{ type: "text", text: `1| content of ${path}` }], isError: false },
      durationMs: 10,
      status: "completed" as const,
    })),
    status: "completed",
    ...extra,
  };
}

describe("process-projection（过程叙事流纯函数投影）", () => {
  it("跨步只读工具自动合并为单个 exploration 簇并吸收其间无正文已完成思考；后续出现正文或变更后簇自动离场", () => {
    const steps: TimelineStep[] = [
      {
        id: "r:step:0",
        stepIndex: 0,
        thinkingText: "先看目录和入口文件",
        text: "我先检查项目结构。",
        toolCalls: [
          {
            toolUseId: "tu-list",
            toolName: "find",
            arguments: { path: "." },
            output: { content: [{ type: "text", text: "src/" }], isError: false },
            durationMs: 12,
            status: "completed",
          },
          {
            toolUseId: "tu-r1",
            toolName: "read",
            arguments: { path: "src/app/App.tsx" },
            output: { content: [{ type: "text", text: "1| export function App()" }], isError: false },
            durationMs: 18,
            status: "completed",
          },
        ],
        status: "completed",
      },
      {
        id: "r:step:1",
        stepIndex: 1,
        thinkingText: "再看时间轴组件细节",
        toolCalls: [
          {
            toolUseId: "tu-r2",
            toolName: "read",
            arguments: { path: "src/features/chat/StepTimeline.tsx" },
            output: { content: [{ type: "text", text: "1| export function StepTimeline()" }], isError: false },
            durationMs: 25,
            status: "completed",
          },
        ],
        status: "completed",
      },
      {
        id: "r:step:2",
        stepIndex: 2,
        text: "定位到问题，开始修改。",
        toolCalls: [
          {
            toolUseId: "tu-edit",
            toolName: "edit",
            arguments: { path: "src/features/chat/StepGroup.tsx", edits: [{ old: "a\nb", new: "a\nc\nd" }] },
            output: { content: [{ type: "text", text: "ok" }], isError: false },
            durationMs: 15,
            status: "completed",
          },
        ],
        status: "running",
      },
    ];

    const blocks = buildProcessBlocks({ steps, isRunning: true });
    expect(blocks.map((b) => b.kind)).toEqual([
      "thinking",
      "narrative",
      "exploration",
      "narrative",
      "action",
    ]);

    const exploration = blocks[2];
    expect(exploration?.kind).toBe("exploration");
    if (exploration?.kind === "exploration") {
      expect(exploration.items.map((item) => item.call.toolUseId)).toEqual(["tu-list", "tu-r1", "tu-r2"]);
      expect(exploration.absorbedThinking.map((t) => t.step.id)).toEqual(["r:step:1"]);
      expect(exploration.active).toBe(false);
      expect(exploration.totalDurationMs).toBe(55);
      expect(formatExplorationSummary(exploration)).toBe("已查阅 2 个文件、1 个目录");
    }

    const searchSteps: TimelineStep[] = [
      {
        id: "s:step:0",
        stepIndex: 0,
        toolCalls: [
          {
            toolUseId: "tu-grep",
            toolName: "grep",
            arguments: { pattern: "search_target" },
            durationMs: 12,
            status: "completed",
          },
          {
            toolUseId: "tu-find-glob",
            toolName: "find",
            arguments: { pattern: "**/*.ts" },
            durationMs: 15,
            status: "completed",
          },
          {
            toolUseId: "tu-read-hit",
            toolName: "read",
            arguments: { path: "src/app/App.tsx" },
            durationMs: 10,
            status: "completed",
          },
        ],
        status: "completed",
      },
    ];
    const searchBlocks = buildProcessBlocks({ steps: searchSteps, isRunning: false });
    expect(searchBlocks).toHaveLength(1);
    if (searchBlocks[0]?.kind === "exploration") {
      expect(formatExplorationSummary(searchBlocks[0])).toBe("已查阅 1 个文件、2 次搜索");
    }
  });

  it("仅 1 项只读工具且无吸收思考时不套壳为探索簇，直接输出为独立单行 action", () => {
    const steps: TimelineStep[] = [
      makeReadStep("r:step:0", 0, ["Cargo.toml"], { text: "先核对配置。" }),
    ];

    const blocks = buildProcessBlocks({ steps, isRunning: true });
    expect(blocks.map((b) => b.kind)).toEqual(["narrative", "action"]);
    expect(blocks[1]?.kind).toBe("action");
  });

  it("报错、中止或带有审批卡的只读工具必须独立拆出，严禁并入探索簇", () => {
    const approval: ApprovalCardItem = {
      sessionId: "s1",
      runId: "r",
      stepIndex: 0,
      toolUseId: "tu-outside",
      toolName: "read",
      arguments: { path: "/etc/hosts" },
      reason: "路径超出工作区",
      rememberOptions: [],
      status: "pending",
    };

    const steps: TimelineStep[] = [
      {
        id: "r:step:0",
        stepIndex: 0,
        toolCalls: [
          {
            toolUseId: "tu-ok1",
            toolName: "read",
            arguments: { path: "a.ts" },
            durationMs: 5,
            status: "completed",
          },
          {
            toolUseId: "tu-ok2",
            toolName: "grep",
            arguments: { pattern: "foo", path: "." },
            durationMs: 6,
            status: "completed",
          },
          {
            toolUseId: "tu-outside",
            toolName: "read",
            arguments: { path: "/etc/hosts" },
            status: "running",
          },
          {
            toolUseId: "tu-err",
            toolName: "read",
            arguments: { path: "missing.ts" },
            output: { content: [{ type: "text", text: "文件不存在" }], isError: true },
            status: "error",
          },
          {
            toolUseId: "tu-cancel",
            toolName: "read",
            arguments: { path: "aborted.ts" },
            status: "cancelled",
          },
        ],
        status: "running",
      },
    ];

    const blocks = buildProcessBlocks({
      steps,
      isRunning: true,
      approvalsByStepId: new Map([["r:step:0", [approval]]]),
    });

    expect(blocks.map((b) => b.kind)).toEqual(["exploration", "action", "action", "action"]);
    if (blocks[0]?.kind === "exploration") {
      expect(blocks[0].items.map((item) => item.call.toolUseId)).toEqual(["tu-ok1", "tu-ok2"]);
      expect(blocks[0].active).toBe(false);
    }
    if (blocks[1]?.kind === "action") {
      expect(blocks[1].call.toolUseId).toBe("tu-outside");
      expect(blocks[1].approvals).toHaveLength(1);
    }
    if (blocks[2]?.kind === "action") {
      expect(blocks[2].call.toolUseId).toBe("tu-err");
    }
    if (blocks[3]?.kind === "action") {
      expect(blocks[3].call.toolUseId).toBe("tu-cancel");
      expect(blocks[3].call.status).toBe("cancelled");
    }
  });

  it("thinkingRunning 严格在收到正文、工具或 modelDurationMs 后收敛；探索簇后含正文的步骤不吸收其思考", () => {
    const baseThinking: TimelineStep = {
      id: "th:step:0",
      stepIndex: 0,
      thinkingText: "分析根因",
      toolCalls: [],
      status: "running",
    };

    const stillThinking = buildProcessBlocks({ steps: [baseThinking], isRunning: true });
    expect(stillThinking[0]?.kind === "thinking" && stillThinking[0].running).toBe(true);

    // 收到正文 -> thinking.running 转为 false。
    const withText = buildProcessBlocks({
      steps: [{ ...baseThinking, text: "已定位" }],
      isRunning: true,
    });
    expect(withText[0]?.kind === "thinking" && withText[0].running).toBe(false);

    // 收到工具调用 -> thinking.running 转为 false。
    const withTool = buildProcessBlocks({
      steps: [
        {
          ...baseThinking,
          toolCalls: [{ toolUseId: "tu-1", toolName: "read", arguments: { path: "a.ts" }, status: "running" }],
        },
      ],
      isRunning: true,
    });
    expect(withTool[0]?.kind === "thinking" && withTool[0].running).toBe(false);

    // 收到 modelDurationMs（模型阶段结束）-> thinking.running 转为 false。
    const withModelDone = buildProcessBlocks({
      steps: [{ ...baseThinking, modelDurationMs: 420 }],
      isRunning: true,
    });
    expect(withModelDone[0]?.kind === "thinking" && withModelDone[0].running).toBe(false);

    // 前序已有探索簇，但后续步兼有思考、正文与只读调用：严禁把该步思考吸收进前序探索簇。
    const nonAbsorbed = buildProcessBlocks({
      steps: [
        makeReadStep("na:step:0", 0, ["a.ts", "b.ts"]),
        {
          id: "na:step:1",
          stepIndex: 1,
          thinkingText: "总结前两份文件再读第三份",
          text: "前两份文件核对完毕，接着看 c.ts。",
          toolCalls: [
            {
              toolUseId: "na-r3",
              toolName: "read",
              arguments: { path: "c.ts" },
              durationMs: 9,
              status: "completed",
            },
          ],
          status: "completed",
        },
      ],
      isRunning: true,
    });
    expect(nonAbsorbed.map((b) => b.kind)).toEqual(["exploration", "thinking", "narrative", "action"]);
    if (nonAbsorbed[0]?.kind === "exploration") {
      expect(nonAbsorbed[0].absorbedThinking).toHaveLength(0);
    }
  });

  it("closingStepId 命中时跳过该步正文避免与底部收尾正文重复；isFrontier 仅标记最新前沿动作", () => {
    const steps: TimelineStep[] = [
      {
        id: "r:step:0",
        stepIndex: 0,
        toolCalls: [
          {
            toolUseId: "tu-term-1",
            toolName: "exec",
            arguments: { command: "bun test" },
            output: { content: [{ type: "text", text: "exit 0\nok\n" }], isError: false },
            durationMs: 500,
            status: "completed",
          },
        ],
        status: "completed",
      },
      {
        id: "r:step:1",
        stepIndex: 1,
        text: "全部通过。",
        toolCalls: [],
        status: "completed",
      },
    ];

    const blocksDone = buildProcessBlocks({
      steps,
      isRunning: false,
      closingStepId: "r:step:1",
    });
    expect(blocksDone.map((b) => b.kind)).toEqual(["action"]);
    if (blocksDone[0]?.kind === "action") {
      expect(blocksDone[0].isFrontier).toBe(false);
    }

    const runningBlocks = buildProcessBlocks({
      steps: [
        {
          id: "r:step:0",
          stepIndex: 0,
          toolCalls: [
            {
              toolUseId: "tu-term-1",
              toolName: "exec",
              arguments: { command: "bun test" },
              output: { content: [{ type: "text", text: "exit 0\nok\n" }], isError: false },
              durationMs: 500,
              status: "completed",
            },
          ],
          status: "completed",
        },
        {
          id: "r:step:1",
          stepIndex: 1,
          text: "再运行一次构建。",
          toolCalls: [],
          status: "running",
        },
      ],
      isRunning: true,
    });
    expect(runningBlocks.map((b) => b.kind)).toEqual(["action", "narrative"]);
    if (runningBlocks[0]?.kind === "action") {
      expect(runningBlocks[0].isFrontier).toBe(false);
    }
  });

  it("formatEditDiffStats 准确统计增删行数，纯新增/纯删除省略零侧，无差异返回 null", () => {
    expect(formatEditDiffStats({ edits: [{ old: "a\nb\nc", new: "a\nx\ny\nc" }] })).toBe("+2 -1");
    expect(
      formatEditDiffStats({
        edits: [
          { old: "a", new: "a\nb" },
          { old: "c", new: "c\nd" },
        ],
      }),
    ).toBe("+2");
    expect(formatEditDiffStats({ edits: [{ old: "a\nb", new: "a" }] })).toBe("-1");
    expect(formatEditDiffStats({ edits: [{ old: "same", new: "same" }] })).toBeNull();
    expect(formatEditDiffStats({ path: "x.ts" })).toBeNull();
  });

  it("超长任务按需折叠：不足阈值不折叠；达到阈值时折叠前序已完结块并生成语义摘要，绝不折叠运行中或待审批块", () => {
    const shortSteps: TimelineStep[] = Array.from({ length: 5 }, (_, i) => ({
      id: `short:step:${i}`,
      stepIndex: i,
      text: `说明 ${i}`,
      toolCalls: [],
      status: "completed" as const,
    }));
    const shortBlocks = buildProcessBlocks({ steps: shortSteps, isRunning: true });
    const shortSplit = splitProcessBlocksForFolding(shortBlocks);
    expect(shortSplit.folded).toHaveLength(0);
    expect(shortSplit.visible).toHaveLength(shortBlocks.length);

    // 构造 12 个语义块（探索 + 修改 + 运行 + 说明），阈值 6 + 4 = 10，应折叠前 6 块、保留末尾 6 块。
    const longSteps: TimelineStep[] = [
      makeReadStep("long:step:0", 0, ["a.ts", "b.ts"]),
      {
        id: "long:step:1",
        stepIndex: 1,
        text: "开始修改第一批文件。",
        toolCalls: [
          {
            toolUseId: "tu-e1",
            toolName: "edit",
            arguments: { path: "a.ts", edits: [{ old: "1", new: "2" }] },
            durationMs: 10,
            status: "completed",
          },
          {
            toolUseId: "tu-cmd1",
            toolName: "exec",
            arguments: { command: "bun test" },
            output: { content: [{ type: "text", text: "exit 1" }], isError: true },
            durationMs: 400,
            status: "error",
          },
        ],
        status: "completed",
      },
      {
        id: "long:step:2",
        stepIndex: 2,
        text: "修复测试失败。",
        toolCalls: [
          {
            toolUseId: "tu-e2",
            toolName: "write",
            arguments: { path: "c.ts", content: "export const c = 1;" },
            durationMs: 8,
            status: "completed",
          },
        ],
        status: "completed",
      },
      ...Array.from({ length: 6 }, (_, idx) => ({
        id: `long:step:${idx + 3}`,
        stepIndex: idx + 3,
        text: `后期阶段 ${idx + 1}`,
        toolCalls: [],
        status: idx === 5 ? ("running" as const) : ("completed" as const),
      })),
    ];

    const longBlocks = buildProcessBlocks({ steps: longSteps, isRunning: true });
    expect(longBlocks.length).toBeGreaterThanOrEqual(RECENT_VISIBLE_BLOCKS + MIN_FOLDED_PREFIX_BLOCKS);
    const split = splitProcessBlocksForFolding(longBlocks);
    expect(split.visible).toHaveLength(RECENT_VISIBLE_BLOCKS);
    expect(split.folded).toHaveLength(longBlocks.length - RECENT_VISIBLE_BLOCKS);

    const summary = formatFoldedPrefixSummary(split.folded);
    expect(summary).toContain("更早过程");
    expect(summary).toContain("查阅 2 个文件");
    expect(summary).toContain("修改 2 个文件");
    expect(summary).toContain("运行 1 次命令");
    expect(summary).toContain("1 项失败");

    // 若前序第 2 块带未决审批卡，必须停在它之前（不足 MIN_FOLDED_PREFIX_BLOCKS 时直接不折叠）。
    const pendingCard: ApprovalCardItem = {
      sessionId: "s1",
      runId: "long",
      stepIndex: 1,
      toolUseId: "tu-e1",
      toolName: "edit",
      arguments: { path: "a.ts" },
      reason: "需审批",
      rememberOptions: [],
      status: "pending",
    };
    const blocksWithEarlyPending = buildProcessBlocks({
      steps: longSteps,
      isRunning: true,
      approvalsByStepId: new Map([["long:step:1", [pendingCard]]]),
    });
    const safeSplit = splitProcessBlocksForFolding(blocksWithEarlyPending);
    expect(safeSplit.folded).toHaveLength(0);
    expect(safeSplit.visible).toHaveLength(blocksWithEarlyPending.length);
  });

  it("T-053 已批准只读工具恢复并入探索簇，未决或被拒审批仍独立露出；已批准兜底卡不产出空 trailing_approvals", () => {
    const approvedList: ApprovalCardItem = {
      sessionId: "s1",
      runId: "r-ap",
      stepIndex: 0,
      toolUseId: "tu-list",
      toolName: "find",
      arguments: { path: "." },
      reason: "默认策略",
      rememberOptions: [],
      status: "approved",
      submittedDecision: { kind: "approve_once" },
    };
    const approvedTrailing: ApprovalCardItem = {
      sessionId: "s1",
      runId: "r-ap",
      stepIndex: 0,
      toolUseId: "tu-orphan-approved",
      toolName: "read",
      arguments: { path: "README.md" },
      reason: "默认策略",
      rememberOptions: [],
      status: "approved",
      submittedDecision: { kind: "approve_once" },
    };
    const deniedRead: ApprovalCardItem = {
      sessionId: "s1",
      runId: "r-ap",
      stepIndex: 1,
      toolUseId: "tu-denied",
      toolName: "read",
      arguments: { path: "/etc/hosts" },
      reason: "越界读取",
      rememberOptions: [],
      status: "denied",
      resolvedReason: "用户拒绝",
    };
    const abortedRead: ApprovalCardItem = {
      sessionId: "s1",
      runId: "r-ap",
      stepIndex: 1,
      toolUseId: "tu-aborted-running",
      toolName: "read",
      arguments: { path: "notes.md" },
      reason: "读取需审批",
      rememberOptions: [],
      status: "aborted",
    };
    const steps: TimelineStep[] = [
      {
        id: "r-ap:step:0",
        stepIndex: 0,
        toolCalls: [
          {
            toolUseId: "tu-list",
            toolName: "find",
            arguments: { path: "." },
            durationMs: 20,
            status: "completed",
          },
        ],
        status: "completed",
      },
      {
        id: "r-ap:step:1",
        stepIndex: 1,
        toolCalls: [
          {
            toolUseId: "tu-read",
            toolName: "read",
            arguments: { path: "Cargo.toml" },
            durationMs: 4,
            status: "completed",
          },
          {
            toolUseId: "tu-denied",
            toolName: "read",
            arguments: { path: "/etc/hosts" },
            status: "running",
          },
          {
            toolUseId: "tu-aborted-running",
            toolName: "read",
            arguments: { path: "notes.md" },
            startedAtMs: 1000,
            pausedAtMs: 1200,
            status: "running",
          },
        ],
        status: "running",
      },
    ];

    const blocks = buildProcessBlocks({
      steps,
      isRunning: true,
      approvalsByStepId: new Map([
        ["r-ap:step:0", [approvedList, approvedTrailing]],
        ["r-ap:step:1", [deniedRead, abortedRead]],
      ]),
    });

    // 已批准的 find 与相邻 read 合并为同一探索簇，approvedTrailing 不打断探索簇也不产生空块，
    // 被拒绝与审批已中止（即便 call.status 仍为 running）的只读调用均独立露出，不丢失中止上下文。
    expect(blocks.map((b) => b.kind)).toEqual(["exploration", "action", "action"]);
    if (blocks[0]?.kind === "exploration") {
      expect(blocks[0].items.map((item) => item.call.toolUseId)).toEqual(["tu-list", "tu-read"]);
      expect(formatExplorationSummary(blocks[0])).toBe("已查阅 1 个文件、1 个目录");
    }
    if (blocks[1]?.kind === "action") {
      expect(blocks[1].call.toolUseId).toBe("tu-denied");
      expect(blocks[1].approvals).toHaveLength(1);
    }
    if (blocks[2]?.kind === "action") {
      expect(blocks[2].call.toolUseId).toBe("tu-aborted-running");
      expect(blocks[2].approvals).toHaveLength(1);
    }
  });
});
