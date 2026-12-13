// @vitest-environment node
import { describe, expect, it } from "vitest";

import type {
  ContextStatusDto,
  SessionCompactionDto,
  SessionSummaryDto,
  TraceStepDto,
} from "@/types/ipc-chat";
import type { ChatMessage } from "@/types/ui-chat";

import {
  clearMissingApiKeyError,
  commitUserMessageInTranscript,
  computeRecentWorkspaces,
  deriveSessionTitle,
  deriveTitleFromContent,
  mergeDetailWithTerminal,
  mergeInitialSessionsList,
  mergePersistedSessionField,
  omitRecordKey,
  recordStreamCompactedInTranscript,
  SESSION_TITLE_MAX_CHARS,
  sortSessionsByRecency,
  updateContextStatusInTranscript,
  type SessionRunState,
  type SessionTerminalSnapshot,
  type SessionTranscriptState,
} from "./session-helpers";

function makeSession(overrides: Partial<SessionSummaryDto> & { id: string }): SessionSummaryDto {
  return {
    title: "测试会话",
    approvalMode: "auto_edit",
    createdAtMs: 1000,
    updatedAtMs: 1000,
    isActive: false,
    ...overrides,
  };
}

describe("session-helpers 纯函数", () => {
  it("deriveTitleFromContent 按首行截断 48 个 Unicode 字符且空白回退新对话", () => {
    expect(deriveTitleFromContent("   \n\t  ")).toBe("新对话");
    expect(deriveTitleFromContent("  第一行标题\n第二行正文")).toBe("第一行标题");
    const longTitle = "中".repeat(60);
    expect(Array.from(deriveTitleFromContent(longTitle))).toHaveLength(SESSION_TITLE_MAX_CHARS);
  });

  it("deriveSessionTitle 取首条用户消息，纯图空文本兜底图片消息，无用户消息回退新对话", () => {
    expect(deriveSessionTitle([])).toBe("新对话");
    expect(
      deriveSessionTitle([
        { id: "m1", role: "assistant", content: "欢迎", status: "completed" },
        { id: "m2", role: "user", content: "检查目录结构" },
      ]),
    ).toBe("检查目录结构");
    expect(
      deriveSessionTitle([
        {
          id: "m1",
          role: "user",
          content: "   ",
          attachments: [
            {
              sha256: "a".repeat(64),
              mediaType: "image/png",
              byteSize: 100,
              width: 10,
              height: 10,
            },
          ],
        },
      ]),
    ).toBe("图片消息");
  });

  it("sortSessionsByRecency 按 updatedAtMs 降序、createdAtMs 降序、id 升序稳定排序", () => {
    const sorted = sortSessionsByRecency([
      makeSession({ id: "s-b", createdAtMs: 100, updatedAtMs: 200 }),
      makeSession({ id: "s-a", createdAtMs: 100, updatedAtMs: 200 }),
      makeSession({ id: "s-c", createdAtMs: 150, updatedAtMs: 200 }),
      makeSession({ id: "s-d", createdAtMs: 50, updatedAtMs: 300 }),
    ]);
    expect(sorted.map((s) => s.id)).toEqual(["s-d", "s-c", "s-a", "s-b"]);
  });

  it("mergeInitialSessionsList 过滤已删会话、保留本地重命名与进行中运行态", () => {
    const activeRuns = new Map<string, SessionRunState>([
      ["s-live", {} as SessionRunState],
    ]);
    const prev = [
      makeSession({ id: "s-local-only", title: "刚新建", updatedAtMs: 500, isActive: true }),
      makeSession({ id: "s-disk", title: "本地标题", updatedAtMs: 600, isActive: false }),
      makeSession({ id: "s-deleted", title: "已删", updatedAtMs: 900 }),
    ];
    const disk = [
      makeSession({ id: "s-disk", title: "磁盘旧标题", updatedAtMs: 400, isActive: false }),
      makeSession({ id: "s-live", title: "后台生成中", updatedAtMs: 300, isActive: false }),
      makeSession({ id: "s-deleted", title: "磁盘残余", updatedAtMs: 950 }),
    ];
    const merged = mergeInitialSessionsList(
      prev,
      disk,
      new Set(["s-deleted"]),
      new Map([["s-disk", "重命名后的标题"]]),
      activeRuns,
    );
    expect(merged.map((s) => s.id)).toEqual(["s-disk", "s-local-only", "s-live"]);
    expect(merged.find((s) => s.id === "s-disk")).toMatchObject({
      title: "重命名后的标题",
      updatedAtMs: 600,
    });
    expect(merged.find((s) => s.id === "s-live")?.isActive).toBe(true);
  });

  it("mergeDetailWithTerminal 在用户消息未落盘、助手已落盘和无助手正文三条分支上正确合并", () => {
    const step1: TraceStepDto = {
      id: "run-2:step-0",
      stepIndex: 0,
      status: "failed",
      text: "半截回复",
      usage: { inputTokens: 10, outputTokens: 5 },
      toolCalls: [],
      error: "网络中断",
    };
    const terminal: SessionTerminalSnapshot = {
      outcome: "failed",
      error: { code: "PROVIDER_ERROR", message: "网络中断", retryable: true },
      assistantMessageId: "msg-a2",
      userMessage: {
        id: "s-1:msg:2",
        role: "user",
        content: "第二问",
        createdAtMs: 1_733_100_020_000,
      },
      expectedUserCount: 2,
      content: "半截回复",
      runId: "run-2",
      finishedAtMs: 1_733_100_025_000,
      steps: [step1],
    };

    // 1. 用户消息尚未落盘时补齐本轮提问与终态助手占位，保留真实 userMessage 与 finishedAtMs，不修改上一轮。
    const beforeUserPersisted: ChatMessage[] = [
      { id: "m1", role: "user", content: "第一问", createdAtMs: 1_733_100_010_000 },
      {
        id: "m2",
        role: "assistant",
        content: "第一答",
        createdAtMs: 1_733_100_015_000,
        status: "completed",
      },
    ];
    const merged1 = mergeDetailWithTerminal(beforeUserPersisted, terminal);
    expect(merged1).toHaveLength(4);
    expect(merged1[1]?.status).toBe("completed");
    expect(merged1[2]).toEqual(terminal.userMessage);
    expect(merged1[3]).toMatchObject({
      id: "msg-a2",
      status: "failed",
      content: "半截回复",
      createdAtMs: 1_733_100_025_000,
      usage: { inputTokens: 10, outputTokens: 5 },
      runId: "run-2",
    });

    // 2. 用户消息已落盘但无助手正文时追加终态助手占位并携带 finishedAtMs。
    const userOnlyPersisted: ChatMessage[] = [
      ...beforeUserPersisted,
      { id: "s-1:msg:2", role: "user", content: "第二问", createdAtMs: 1_733_100_020_000 },
    ];
    const merged2 = mergeDetailWithTerminal(userOnlyPersisted, terminal);
    expect(merged2).toHaveLength(4);
    expect(merged2[3]).toMatchObject({
      status: "failed",
      createdAtMs: 1_733_100_025_000,
    });

    // 3. 助手消息已落盘时就地合并 steps、更新终态、重算 usage，并保留落盘时间（缺省时回落 finishedAtMs）。
    const assistantPersisted: ChatMessage[] = [
      ...userOnlyPersisted,
      { id: "m4", role: "assistant", content: "旧正文", status: "completed", steps: [] },
    ];
    const merged3 = mergeDetailWithTerminal(assistantPersisted, terminal);
    expect(merged3).toHaveLength(4);
    expect(merged3[3]).toMatchObject({
      status: "failed",
      content: "半截回复",
      createdAtMs: 1_733_100_025_000,
      usage: { inputTokens: 10, outputTokens: 5 },
    });

    const assistantWithDiskTs: ChatMessage[] = [
      ...userOnlyPersisted,
      {
        id: "m4",
        role: "assistant",
        content: "旧正文",
        createdAtMs: 1_733_100_024_000,
        status: "completed",
        steps: [],
      },
    ];
    expect(mergeDetailWithTerminal(assistantWithDiskTs, terminal)[3]?.createdAtMs).toBe(
      1_733_100_024_000,
    );
  });

  it("commitUserMessageInTranscript 原位替换乐观用户消息临时 ID 并写入权威 createdAtMs，未命中时返回原引用", () => {
    const prev: Record<string, SessionTranscriptState> = {
      s1: {
        error: null,
        messages: [
          { id: "msg-1", role: "user", content: "你好" },
          { id: "msg-2", role: "assistant", content: "", status: "streaming", runId: "r1" },
        ],
      },
    };
    const committed = commitUserMessageInTranscript(prev, "s1", "msg-1", {
      messageId: "s1:msg:0",
      createdAtMs: 1_733_100_010_000,
    });
    expect(committed.s1?.messages[0]).toEqual({
      id: "s1:msg:0",
      role: "user",
      content: "你好",
      createdAtMs: 1_733_100_010_000,
    });
    expect(committed.s1?.messages[1]?.id).toBe("msg-2");

    // 重复或未知消息 ID 不改变引用
    expect(
      commitUserMessageInTranscript(committed, "s1", "msg-1", {
        messageId: "s1:msg:0",
        createdAtMs: 1_733_100_010_000,
      }),
    ).toBe(committed);
    expect(
      commitUserMessageInTranscript(prev, "missing", "msg-1", {
        messageId: "s1:msg:0",
        createdAtMs: 1_733_100_010_000,
      }),
    ).toBe(prev);
  });

  it("clearMissingApiKeyError 仅清理 MISSING_API_KEY 且无变化时返回原引用", () => {
    const unchanged: Record<string, SessionTranscriptState> = {
      s1: {
        messages: [],
        error: { code: "PROVIDER_ERROR", message: "超时", retryable: true },
      },
    };
    expect(clearMissingApiKeyError(unchanged)).toBe(unchanged);

    const mixed: Record<string, SessionTranscriptState> = {
      s1: {
        messages: [],
        error: { code: "MISSING_API_KEY", message: "未配置", retryable: false },
      },
      s2: {
        messages: [],
        error: { code: "INVALID_WORKSPACE", message: "路径无效", retryable: false },
      },
    };
    const cleared = clearMissingApiKeyError(mixed);
    expect(cleared.s1?.error).toBeNull();
    expect(cleared.s2?.error?.code).toBe("INVALID_WORKSPACE");
  });

  it("omitRecordKey 与 computeRecentWorkspaces 保持引用与去重顺序语义", () => {
    const rec = { a: 1, b: 2 };
    expect(omitRecordKey(rec, "missing")).toBe(rec);
    expect(omitRecordKey(rec, "a")).toEqual({ b: 2 });

    const recent = computeRecentWorkspaces(
      ["/repo/new", "/repo/shared"],
      [
        makeSession({ id: "s1", workspaceRoot: "/repo/shared" }),
        makeSession({ id: "s2", workspaceRoot: "/repo/old" }),
        makeSession({ id: "s3" }),
      ],
    );
    expect(recent).toEqual(["/repo/new", "/repo/shared", "/repo/old"]);
  });

  it("mergePersistedSessionField 局部合并单字段更新且不抹除同会话并发改动与清除后置空工作区", () => {
    const prev: SessionSummaryDto[] = [
      makeSession({
        id: "s1",
        title: "本地新标题",
        workspaceRoot: "/repo/a",
        approvalMode: "auto_edit",
        updatedAtMs: 500,
      }),
    ];

    const afterMode = mergePersistedSessionField(
      prev,
      makeSession({
        id: "s1",
        title: "旧后端标题",
        approvalMode: "read_only",
        updatedAtMs: 400,
      }),
      () => false,
      "approvalMode",
    );
    expect(afterMode[0]).toMatchObject({
      id: "s1",
      title: "本地新标题",
      workspaceRoot: "/repo/a",
      approvalMode: "read_only",
      updatedAtMs: 500,
    });

    const afterClearWorkspace = mergePersistedSessionField(
      afterMode,
      makeSession({
        id: "s1",
        approvalMode: "auto_edit",
        updatedAtMs: 600,
      }),
      () => true,
      "workspaceRoot",
    );
    expect(afterClearWorkspace[0]?.workspaceRoot).toBeUndefined();
    expect(afterClearWorkspace[0]).toMatchObject({
      title: "本地新标题",
      approvalMode: "read_only",
      updatedAtMs: 600,
      isActive: true,
    });
  });

  it("流中上下文更新保留既有 exact 跨过非硬裁剪 exact_plus_delta，并在新 exact、estimated、硬裁剪或压缩时立即刷新/清空", () => {
    const exactStatus: ContextStatusDto = {
      usedTokens: 40_000,
      breakdown: {
        systemTokens: 2_000,
        toolsTokens: 8_000,
        summaryTokens: 0,
        conversationTokens: 20_000,
        toolIoTokens: 10_000,
        mediaTokens: 0,
      },
      windowTokens: 100_000,
      windowTokensKnown: true,
      inputBudgetTokens: 90_000,
      autoCompactThresholdTokens: 76_500,
      usageSource: "exact",
      compactionRecommended: false,
      appliedMicroPrune: false,
      appliedHardTruncate: false,
    };

    const initial: Record<string, SessionTranscriptState> = {
      s1: { messages: [], error: null, contextStatus: exactStatus },
    };

    // 非硬裁剪 exact_plus_delta 不覆盖已有 exact（返回原引用避免多余重渲染）
    const afterDelta = updateContextStatusInTranscript(initial, "s1", {
      ...exactStatus,
      usedTokens: 48_000,
      usageSource: "exact_plus_delta",
    });
    expect(afterDelta).toBe(initial);
    expect(afterDelta.s1?.contextStatus?.usedTokens).toBe(40_000);

    // 新的 exact 立即刷新
    const newerExact: ContextStatusDto = { ...exactStatus, usedTokens: 52_000 };
    const afterNewExact = updateContextStatusInTranscript(afterDelta, "s1", newerExact);
    expect(afterNewExact.s1?.contextStatus?.usedTokens).toBe(52_000);

    // 硬裁剪即便是 exact_plus_delta 也立即覆盖（防止继续显示过期的未裁剪精确值）
    const afterHardTruncate = updateContextStatusInTranscript(afterNewExact, "s1", {
      ...exactStatus,
      usedTokens: 60_000,
      usageSource: "exact_plus_delta",
      appliedHardTruncate: true,
    });
    expect(afterHardTruncate.s1?.contextStatus?.appliedHardTruncate).toBe(true);
    expect(afterHardTruncate.s1?.contextStatus?.usageSource).toBe("exact_plus_delta");

    // 锚点失效退化为 estimated 立即覆盖原 exact
    const afterEstimated = updateContextStatusInTranscript(afterNewExact, "s1", {
      ...exactStatus,
      usedTokens: 15_000,
      usageSource: "estimated",
    });
    expect(afterEstimated.s1?.contextStatus?.usageSource).toBe("estimated");

    // 无既有 exact 的新会话正常接收 exact_plus_delta
    const emptyState: Record<string, SessionTranscriptState> = {
      s2: { messages: [], error: null, contextStatus: null },
    };
    const afterFreshDelta = updateContextStatusInTranscript(emptyState, "s2", {
      ...exactStatus,
      usageSource: "exact_plus_delta",
    });
    expect(afterFreshDelta.s2?.contextStatus?.usageSource).toBe("exact_plus_delta");

    // 流中压缩提交后立即清空过期 exact 快照
    const compaction: SessionCompactionDto = {
      id: "cmp-1",
      sessionId: "s1",
      anchorTurnSeq: 1,
      sourceMaxSeq: 2,
      firstKeptSeq: 3,
      summaryText: "摘要",
      triggerKind: "auto",
      tokensBefore: 52_000,
      tokensAfter: 12_000,
      readFiles: [],
      modifiedFiles: [],
      createdAtMs: 2_000,
    };
    const afterCompacted = recordStreamCompactedInTranscript(afterNewExact, "s1", compaction);
    expect(afterCompacted.s1?.contextStatus).toBeNull();
    expect(afterCompacted.s1?.compactions).toEqual([compaction]);
  });
});
