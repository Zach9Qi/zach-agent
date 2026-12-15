// 过程叙事流纯视图投影：把按步存储的 TimelineStep[] 拍平为无步界的语义工作块序列，
// 执行跨步只读探索聚类、变更统计提取与超长任务前序按需折叠（T-052）。
// 零 React/DOM 依赖，保持严格单向 DAG（G-02）。

import { diffLines } from "@/lib/line-diff";
import { asArgRecord, getBuiltinToolCategory, parseEditOps } from "@/shared/builtin-tools";
import type { TraceAttemptDto } from "@/types/ipc-chat";
import type { ApprovalCardItem, TimelineStep, TimelineToolCall } from "@/types/ui-chat";

import {
  isPendingApproval,
  isVisibleFallbackApproval,
  partitionStepApprovals,
} from "./step-projection";

/** 超长任务按需折叠参数：末尾保留 6 块直接可见，前序至少满 4 块才折叠避免无意义套壳。 */
export const RECENT_VISIBLE_BLOCKS = 6;
export const MIN_FOLDED_PREFIX_BLOCKS = 4;

type ExplorationCallKind = "file" | "dir" | "search" | "skill" | "skill_resource";

function classifyExplorationCall(call: TimelineToolCall): ExplorationCallKind {
  if (call.toolName === "load_skill") return "skill";
  if (call.toolName === "read_skill_resource") return "skill_resource";
  if (call.toolName === "grep") return "search";
  if (call.toolName === "find") {
    const record = asArgRecord(call.arguments);
    return record && typeof record.pattern === "string" && record.pattern.length > 0
      ? "search"
      : "dir";
  }
  return "file";
}

export interface ProcessExplorationItem {
  key: string;
  step: TimelineStep;
  call: TimelineToolCall;
}

export interface ProcessThinkingEntry {
  key: string;
  step: TimelineStep;
  running: boolean;
}

export type ProcessBlock =
  | {
      kind: "thinking";
      key: string;
      step: TimelineStep;
      running: boolean;
    }
  | {
      kind: "narrative";
      key: string;
      step: TimelineStep;
      text: string;
      running: boolean;
    }
  | {
      kind: "exploration";
      key: string;
      items: ProcessExplorationItem[];
      absorbedThinking: ProcessThinkingEntry[];
      active: boolean;
      totalDurationMs: number | undefined;
    }
  | {
      kind: "action";
      key: string;
      step: TimelineStep;
      call: TimelineToolCall;
      approvals: readonly ApprovalCardItem[];
      isFrontier: boolean;
    }
  | {
      kind: "trailing_approvals";
      key: string;
      step: TimelineStep;
      approvals: readonly ApprovalCardItem[];
    }
  | {
      kind: "abnormal";
      key: string;
      step: TimelineStep;
    }
  | {
      kind: "attempts";
      key: string;
      step: TimelineStep;
      attempts: readonly TraceAttemptDto[];
    };

export interface BuildProcessBlocksInput {
  steps: readonly TimelineStep[];
  isRunning: boolean;
  closingStepId?: string | null | undefined;
  approvalsByStepId?: ReadonlyMap<string, readonly ApprovalCardItem[]> | undefined;
}

interface PendingExplorationGroup {
  items: ProcessExplorationItem[];
  absorbedThinking: ProcessThinkingEntry[];
}

function isExplorationToolCall(
  call: TimelineToolCall,
  attachedApprovals: readonly ApprovalCardItem[],
): boolean {
  // 仅已知只读内置工具可归入探索簇；报错、中止或存在未决/被拒/已中止审批的调用必须独立露出，
  // 审批通过后卡片退场，恢复正常探索簇合并（T-053）。
  if (getBuiltinToolCategory(call.toolName) !== "exploration") return false;
  if (call.status === "error" || call.status === "cancelled") return false;
  if (
    attachedApprovals.some(
      (card) => isPendingApproval(card) || card.status === "denied" || card.status === "aborted",
    )
  ) {
    return false;
  }
  return true;
}

function sumExplorationDuration(items: readonly ProcessExplorationItem[]): number | undefined {
  let sum = 0;
  let hasAny = false;
  for (const item of items) {
    if (item.call.durationMs !== undefined) {
      sum += Math.max(0, item.call.durationMs);
      hasAny = true;
    }
  }
  return hasAny ? sum : undefined;
}

function flushExplorationGroup(
  blocks: ProcessBlock[],
  group: PendingExplorationGroup | null,
): null {
  if (!group || group.items.length === 0) return null;
  const first = group.items[0];
  if (!first) return null;
  // 仅有 1 条只读调用且无吸收思考时直接按单行动作渲染，不额外套探索簇。
  if (group.items.length === 1 && group.absorbedThinking.length === 0) {
    blocks.push({
      kind: "action",
      key: first.key,
      step: first.step,
      call: first.call,
      approvals: [],
      isFrontier: false,
    });
    return null;
  }
  blocks.push({
    kind: "exploration",
    key: `explore:${first.call.toolUseId}`,
    items: group.items,
    absorbedThinking: group.absorbedThinking,
    active: false,
    totalDurationMs: sumExplorationDuration(group.items),
  });
  return null;
}

/** 将步骤列表投影为无步界的过程叙事块序列。 */
export function buildProcessBlocks({
  steps,
  isRunning,
  closingStepId = null,
  approvalsByStepId,
}: BuildProcessBlocksInput): ProcessBlock[] {
  const blocks: ProcessBlock[] = [];
  let pendingExploration: PendingExplorationGroup | null = null;

  for (const step of steps) {
    const stepApprovals = approvalsByStepId?.get(step.id) ?? [];
    const { byToolUseId, trailing } = partitionStepApprovals(step.toolCalls, stepApprovals);
    const hasThinking = Boolean(step.thinkingText) || step.hasRedactedThinking === true;
    const visibleText = closingStepId === step.id ? null : (step.text ?? null);
    const hasVisibleText = Boolean(visibleText && visibleText.length > 0);
    const thinkingRunning =
      isRunning &&
      step.status === "running" &&
      !step.text &&
      step.toolCalls.length === 0 &&
      step.modelDurationMs === undefined;

    const firstTool = step.toolCalls[0];
    const firstToolIsExploration =
      firstTool !== undefined &&
      isExplorationToolCall(firstTool, byToolUseId.get(firstTool.toolUseId) ?? []);

    if (hasThinking) {
      const thinkingEntry: ProcessThinkingEntry = {
        key: `${step.id}:thinking`,
        step,
        running: thinkingRunning,
      };
      // 跨步探索期间若当前步无正文、思考已结束且直接衔接只读探索工具，吸收该思考条目避免打断探索簇。
      if (pendingExploration && !hasVisibleText && !thinkingRunning && firstToolIsExploration) {
        pendingExploration.absorbedThinking.push(thinkingEntry);
      } else {
        pendingExploration = flushExplorationGroup(blocks, pendingExploration);
        blocks.push({ kind: "thinking", ...thinkingEntry });
      }
    }

    if (hasVisibleText && visibleText !== null) {
      pendingExploration = flushExplorationGroup(blocks, pendingExploration);
      blocks.push({
        kind: "narrative",
        key: `${step.id}:narrative`,
        step,
        text: visibleText,
        running: isRunning && step.status === "running" && step.toolCalls.length === 0,
      });
    }

    for (const call of step.toolCalls) {
      const attached = byToolUseId.get(call.toolUseId) ?? [];
      if (isExplorationToolCall(call, attached)) {
        if (!pendingExploration) {
          pendingExploration = { items: [], absorbedThinking: [] };
        }
        pendingExploration.items.push({
          key: `${step.id}:tool:${call.toolUseId}`,
          step,
          call,
        });
      } else {
        pendingExploration = flushExplorationGroup(blocks, pendingExploration);
        blocks.push({
          kind: "action",
          key: `${step.id}:tool:${call.toolUseId}`,
          step,
          call,
          approvals: attached,
          isFrontier: false,
        });
      }
    }

    const visibleTrailing = trailing.filter(isVisibleFallbackApproval);
    if (visibleTrailing.length > 0) {
      pendingExploration = flushExplorationGroup(blocks, pendingExploration);
      blocks.push({
        kind: "trailing_approvals",
        key: `${step.id}:approvals`,
        step,
        approvals: visibleTrailing,
      });
    }

    const carrier =
      step.status === "failed" ? "error" : step.status === "cancelled" ? "cancelled" : null;
    if (carrier && !step.toolCalls.some((call) => call.status === carrier)) {
      pendingExploration = flushExplorationGroup(blocks, pendingExploration);
      blocks.push({
        kind: "abnormal",
        key: `${step.id}:abnormal`,
        step,
      });
    }

    if (step.attempts && step.attempts.length > 0) {
      pendingExploration = flushExplorationGroup(blocks, pendingExploration);
      blocks.push({
        kind: "attempts",
        key: `${step.id}:attempts`,
        step,
        attempts: step.attempts,
      });
    }
  }

  flushExplorationGroup(blocks, pendingExploration);

  // 事后标记活跃状态与前沿：只有处于运行态或流末尾的块保持活跃前沿。
  const lastIndex = blocks.length - 1;
  return blocks.map((block, index) => {
    if (block.kind === "exploration") {
      const hasRunningItem = block.items.some((item) => item.call.status === "running");
      const active = hasRunningItem || (isRunning && index === lastIndex);
      return active === block.active ? block : { ...block, active };
    }
    if (block.kind === "action") {
      const isFrontier = block.call.status === "running" || (isRunning && index === lastIndex);
      return isFrontier === block.isFrontier ? block : { ...block, isFrontier };
    }
    return block;
  });
}

/** 格式化探索簇语义摘要，如“已查阅 3 个文件、1 个目录”、“已加载 1 个技能”或“正在查阅 2 个文件”。 */
export function formatExplorationSummary(
  block: Extract<ProcessBlock, { kind: "exploration" }>,
): string {
  let fileCount = 0;
  let dirCount = 0;
  let searchCount = 0;
  let skillCount = 0;
  let skillResourceCount = 0;
  let exploreRunning = false;
  let skillRunning = false;
  let resourceRunning = false;
  for (const item of block.items) {
    const running = item.call.status === "running";
    const kind = classifyExplorationCall(item.call);
    if (kind === "dir") {
      dirCount += 1;
      if (running) exploreRunning = true;
    } else if (kind === "search") {
      searchCount += 1;
      if (running) exploreRunning = true;
    } else if (kind === "skill") {
      skillCount += 1;
      if (running) skillRunning = true;
    } else if (kind === "skill_resource") {
      skillResourceCount += 1;
      if (running) resourceRunning = true;
    } else {
      fileCount += 1;
      if (running) exploreRunning = true;
    }
  }
  const segments: string[] = [];
  const exploreParts: string[] = [];
  if (fileCount > 0) exploreParts.push(`${fileCount} 个文件`);
  if (dirCount > 0) exploreParts.push(`${dirCount} 个目录`);
  if (searchCount > 0) exploreParts.push(`${searchCount} 次搜索`);
  if (exploreParts.length > 0) {
    segments.push(`${exploreRunning ? "正在查阅" : "已查阅"} ${exploreParts.join("、")}`);
  }
  if (skillCount > 0) {
    segments.push(`${skillRunning ? "正在加载" : "已加载"} ${skillCount} 个技能`);
  }
  if (skillResourceCount > 0) {
    segments.push(`${resourceRunning ? "正在读取" : "已读取"} ${skillResourceCount} 份技能参考`);
  }
  return segments.join(" · ");
}

/** 为 edit 入参提取中性灰阶行变更统计（如 `+12 -4`、`+3`、`-2`），无法 diff 或无变更返回 null。 */
export function formatEditDiffStats(args: unknown): string | null {
  const record = asArgRecord(args);
  if (!record) return null;
  const ops = parseEditOps(record);
  if (ops.length === 0) return null;
  let added = 0;
  let removed = 0;
  for (const op of ops) {
    const lines = diffLines(op.old, op.new);
    if (!lines) return null;
    for (const line of lines) {
      if (line.kind === "add") added += 1;
      else if (line.kind === "del") removed += 1;
    }
  }
  if (added === 0 && removed === 0) return null;
  const parts: string[] = [];
  if (added > 0) parts.push(`+${added}`);
  if (removed > 0) parts.push(`-${removed}`);
  return parts.join(" ");
}

function isPinnedProcessBlock(block: ProcessBlock): boolean {
  switch (block.kind) {
    case "thinking":
    case "narrative":
      return block.running;
    case "exploration":
      return block.active;
    case "action":
      return block.call.status === "running" || block.approvals.some(isPendingApproval);
    case "trailing_approvals":
      return block.approvals.some(isPendingApproval);
    case "abnormal":
    case "attempts":
      return false;
  }
}

export interface ProcessBlockFoldSplit {
  folded: ProcessBlock[];
  visible: ProcessBlock[];
}

/**
 * 超长任务按需折叠切分：
 * - 始终保留末尾 RECENT_VISIBLE_BLOCKS 块直接可见；
 * - 仅在连续可折叠前序块（无运行中项与未决审批卡）达到 MIN_FOLDED_PREFIX_BLOCKS 时启用折叠。
 */
export function splitProcessBlocksForFolding(
  blocks: readonly ProcessBlock[],
): ProcessBlockFoldSplit {
  const candidateEnd = Math.max(0, blocks.length - RECENT_VISIBLE_BLOCKS);
  let safeEnd = 0;
  for (let i = 0; i < candidateEnd; i += 1) {
    const block = blocks[i];
    if (!block || isPinnedProcessBlock(block)) break;
    safeEnd = i + 1;
  }
  if (safeEnd < MIN_FOLDED_PREFIX_BLOCKS) {
    return { folded: [], visible: [...blocks] };
  }
  return {
    folded: blocks.slice(0, safeEnd),
    visible: blocks.slice(safeEnd),
  };
}

/** 汇总被折叠的前序过程语义计数，供单行折叠入口展示。 */
export function formatFoldedPrefixSummary(folded: readonly ProcessBlock[]): string {
  let readFiles = 0;
  let listedDirs = 0;
  let searches = 0;
  let loadedSkills = 0;
  let readSkillResources = 0;
  let editedFiles = 0;
  let commands = 0;
  let otherTools = 0;
  let failures = 0;

  function countTool(call: TimelineToolCall): void {
    if (call.status === "error") failures += 1;
    const category = getBuiltinToolCategory(call.toolName);
    if (category === "exploration") {
      const kind = classifyExplorationCall(call);
      if (kind === "dir") listedDirs += 1;
      else if (kind === "search") searches += 1;
      else if (kind === "skill") loadedSkills += 1;
      else if (kind === "skill_resource") readSkillResources += 1;
      else readFiles += 1;
    } else if (category === "mutation") editedFiles += 1;
    else if (call.toolName === "exec") commands += 1;
    else otherTools += 1;
  }

  for (const block of folded) {
    if (block.kind === "exploration") {
      for (const item of block.items) countTool(item.call);
    } else if (block.kind === "action") {
      countTool(block.call);
    } else if (block.kind === "abnormal" && block.step.status === "failed") {
      failures += 1;
    }
  }

  const parts: string[] = [];
  const exploreParts: string[] = [];
  if (readFiles > 0) exploreParts.push(`查阅 ${readFiles} 个文件`);
  if (listedDirs > 0) exploreParts.push(`${readFiles > 0 ? "" : "列出 "}${listedDirs} 个目录`);
  if (searches > 0) exploreParts.push(`${readFiles > 0 || listedDirs > 0 ? "" : "搜索 "}${searches} 次搜索`);
  if (exploreParts.length > 0) {
    parts.push(exploreParts.join("、"));
  }
  if (loadedSkills > 0) parts.push(`加载 ${loadedSkills} 个技能`);
  if (readSkillResources > 0) parts.push(`读取 ${readSkillResources} 份技能参考`);
  if (editedFiles > 0) parts.push(`修改 ${editedFiles} 个文件`);
  if (commands > 0) parts.push(`运行 ${commands} 次命令`);
  if (otherTools > 0) parts.push(`执行 ${otherTools} 项工具`);
  if (failures > 0) parts.push(`${failures} 项失败`);

  if (parts.length === 0) {
    return `更早过程 · ${folded.length} 项记录`;
  }
  return `更早过程 · ${parts.join(" · ")}`;
}
