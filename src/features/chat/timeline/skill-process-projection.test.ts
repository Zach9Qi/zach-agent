// @vitest-environment node
import { describe, expect, it } from "vitest";

import type { TimelineStep } from "@/types/ui-chat";

import {
  buildProcessBlocks,
  formatExplorationSummary,
  formatFoldedPrefixSummary,
  MIN_FOLDED_PREFIX_BLOCKS,
  RECENT_VISIBLE_BLOCKS,
  splitProcessBlocksForFolding,
} from "./process-projection";

describe("process-projection 技能只读工具过程流投影（T-157）", () => {
  it("单次 load_skill（无吸收思考）直接输出独立 action 节点；带吸收思考或相邻只读调用时汇入探索簇", () => {
    const singleSkillSteps: TimelineStep[] = [
      {
        id: "s0",
        stepIndex: 0,
        text: "先加载审查技能。",
        toolCalls: [
          {
            toolUseId: "tu-skill-1",
            toolName: "load_skill",
            arguments: { name: "pr-review" },
            durationMs: 12,
            status: "completed",
          },
        ],
        status: "completed",
      },
      {
        id: "s1",
        stepIndex: 1,
        toolCalls: [
          {
            toolUseId: "tu-edit-1",
            toolName: "edit",
            arguments: { path: "src/a.ts", edits: [{ old: "a", new: "b" }] },
            durationMs: 10,
            status: "completed",
          },
        ],
        status: "running",
      },
    ];
    const singleBlocks = buildProcessBlocks({ steps: singleSkillSteps, isRunning: true });
    expect(singleBlocks.map((b) => b.kind)).toEqual(["narrative", "action", "action"]);
    if (singleBlocks[1]?.kind === "action") {
      expect(singleBlocks[1].call.toolName).toBe("load_skill");
    }

    // 2 个连续只读调用（load_skill + read_skill_resource）自动合并探索簇
    const skillPairSteps: TimelineStep[] = [
      {
        id: "p0",
        stepIndex: 0,
        toolCalls: [
          {
            toolUseId: "tu-ls",
            toolName: "load_skill",
            arguments: { name: "pr-review" },
            durationMs: 8,
            status: "completed",
          },
          {
            toolUseId: "tu-rsr",
            toolName: "read_skill_resource",
            arguments: { skill: "pr-review", path: "references/checklist.md" },
            durationMs: 6,
            status: "completed",
          },
        ],
        status: "completed",
      },
    ];
    const pairBlocks = buildProcessBlocks({ steps: skillPairSteps, isRunning: false });
    expect(pairBlocks).toHaveLength(1);
    if (pairBlocks[0]?.kind === "exploration") {
      expect(formatExplorationSummary(pairBlocks[0])).toBe("已加载 1 个技能 · 已读取 1 份技能参考");
    }

    // 跨步探索期间吸收思考的单个 load_skill 汇总为「已加载 1 个技能」
    const absorbedThinkingSteps: TimelineStep[] = [
      {
        id: "a0",
        stepIndex: 0,
        toolCalls: [
          {
            toolUseId: "tu-r1",
            toolName: "read",
            arguments: { path: "README.md" },
            durationMs: 5,
            status: "completed",
          },
        ],
        status: "completed",
      },
      {
        id: "a1",
        stepIndex: 1,
        text: "然后加载技能。",
        toolCalls: [],
        status: "completed",
      },
      {
        id: "a2",
        stepIndex: 2,
        toolCalls: [
          {
            toolUseId: "tu-r2",
            toolName: "read",
            arguments: { path: "Cargo.toml" },
            durationMs: 4,
            status: "completed",
          },
        ],
        status: "completed",
      },
      {
        id: "a3",
        stepIndex: 3,
        thinkingText: "加载对应规范技能",
        toolCalls: [
          {
            toolUseId: "tu-ls2",
            toolName: "load_skill",
            arguments: { name: "pr-review" },
            durationMs: 7,
            status: "completed",
          },
        ],
        status: "completed",
      },
    ];
    const mixedBlocks = buildProcessBlocks({ steps: absorbedThinkingSteps, isRunning: false });
    expect(mixedBlocks.map((b) => b.kind)).toEqual(["action", "narrative", "exploration"]);
    const mixedCluster = mixedBlocks[2];
    expect(mixedCluster?.kind).toBe("exploration");
    if (mixedCluster?.kind === "exploration") {
      expect(formatExplorationSummary(mixedCluster)).toBe("已查阅 1 个文件 · 已加载 1 个技能");
    }

    const soloSkillCluster = formatExplorationSummary({
      kind: "exploration",
      key: "explore:tu-only",
      items: [
        {
          key: "k1",
          step: singleSkillSteps[0] as TimelineStep,
          call: {
            toolUseId: "tu-only",
            toolName: "load_skill",
            arguments: { name: "pr-review" },
            status: "completed",
          },
        },
      ],
      absorbedThinking: [],
      active: false,
      totalDurationMs: 12,
    });
    expect(soloSkillCluster).toBe("已加载 1 个技能");

    const runningSkillCluster = formatExplorationSummary({
      kind: "exploration",
      key: "explore:tu-run",
      items: [
        {
          key: "k2",
          step: singleSkillSteps[0] as TimelineStep,
          call: {
            toolUseId: "tu-run",
            toolName: "load_skill",
            arguments: { name: "pr-review" },
            status: "running",
          },
        },
      ],
      absorbedThinking: [],
      active: true,
      totalDurationMs: undefined,
    });
    expect(runningSkillCluster).toBe("正在加载 1 个技能");
  });

  it("报错态的 load_skill 与 read_skill_resource 独立露出绝不并入探索簇，且超长折叠摘要准确计数", () => {
    const steps: TimelineStep[] = [
      {
        id: "err:step:0",
        stepIndex: 0,
        toolCalls: [
          {
            toolUseId: "tu-ok-skill",
            toolName: "load_skill",
            arguments: { name: "pr-review" },
            durationMs: 10,
            status: "completed",
          },
          {
            toolUseId: "tu-ok-res",
            toolName: "read_skill_resource",
            arguments: { skill: "pr-review", path: "references/checklist.md" },
            durationMs: 8,
            status: "completed",
          },
          {
            toolUseId: "tu-err-manual",
            toolName: "load_skill",
            arguments: { name: "deploy-prod" },
            output: {
              content: [{ type: "text", text: "技能 `deploy-prod` 设为仅手动触发（manual_only）" }],
              isError: true,
            },
            durationMs: 2,
            status: "error",
          },
          {
            toolUseId: "tu-err-scripts",
            toolName: "read_skill_resource",
            arguments: { skill: "pr-review", path: "scripts/run.sh" },
            output: {
              content: [{ type: "text", text: "已拒绝越界技能资源路径 `scripts/run.sh`" }],
              isError: true,
            },
            durationMs: 1,
            status: "error",
          },
        ],
        status: "completed",
      },
    ];

    const blocks = buildProcessBlocks({ steps, isRunning: false });
    expect(blocks.map((b) => b.kind)).toEqual(["exploration", "action", "action"]);
    if (blocks[0]?.kind === "exploration") {
      expect(blocks[0].items.map((item) => item.call.toolUseId)).toEqual(["tu-ok-skill", "tu-ok-res"]);
    }
    if (blocks[1]?.kind === "action") {
      expect(blocks[1].call.toolUseId).toBe("tu-err-manual");
    }
    if (blocks[2]?.kind === "action") {
      expect(blocks[2].call.toolUseId).toBe("tu-err-scripts");
    }

    const longSteps: TimelineStep[] = [
      ...steps,
      ...Array.from({ length: RECENT_VISIBLE_BLOCKS + MIN_FOLDED_PREFIX_BLOCKS - 2 }, (_, i) => ({
        id: `tail:step:${i}`,
        stepIndex: i + 1,
        text: `后续步骤 ${i + 1}`,
        toolCalls: [],
        status: "completed" as const,
      })),
    ];
    const longBlocks = buildProcessBlocks({ steps: longSteps, isRunning: false });
    const split = splitProcessBlocksForFolding(longBlocks);
    const foldedSummary = formatFoldedPrefixSummary(split.folded);
    expect(foldedSummary).toContain("加载 2 个技能");
    expect(foldedSummary).toContain("读取 2 份技能参考");
    expect(foldedSummary).toContain("2 项失败");
  });
});
