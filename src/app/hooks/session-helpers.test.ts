import { describe, expect, it, vi } from "vitest";

import type { SessionSummaryDto, TraceStepDto } from "@/types/ipc-chat";
import type { ChatMessage } from "@/types/ui-chat";

import {
  clearMissingApiKeyError,
  commitUserMessageInTranscript,
  computeRecentWorkspaces,
  deriveSessionTitle,
  deriveTitleFromContent,
  detectFallbackPlatform,
  extractTerminalCommandLabels,
  mergeDetailWithTerminal,
  mergeInitialSessionsList,
  omitRecordKey,
  SESSION_TITLE_MAX_CHARS,
  sortSessionsByRecency,
  type SessionRunState,
  type SessionTerminalSnapshot,
  type SessionTranscriptState,
} from "./session-helpers";

function makeSession(overrides: Partial<SessionSummaryDto> & { id: string }): SessionSummaryDto {
  return {
    title: "测试会话",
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

  it("deriveSessionTitle 取首条用户消息，无用户消息回退新对话", () => {
    expect(deriveSessionTitle([])).toBe("新对话");
    expect(
      deriveSessionTitle([
        { id: "m1", role: "assistant", content: "欢迎", status: "completed" },
        { id: "m2", role: "user", content: "检查目录结构" },
      ]),
    ).toBe("检查目录结构");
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

  it("detectFallbackPlatform 根据 navigator.userAgent 区分 macOS 与非 macOS 平台", () => {
    const uaSpy = vi.spyOn(window.navigator, "userAgent", "get");
    try {
      uaSpy.mockReturnValue("Mozilla/5.0 (Macintosh; Intel Mac OS X 14_5)");
      expect(detectFallbackPlatform()).toBe("macos");

      uaSpy.mockReturnValue("Mozilla/5.0 (Windows NT 10.0; Win64; x64)");
      expect(detectFallbackPlatform()).toBe("windows");
    } finally {
      uaSpy.mockRestore();
    }
  });

  it("extractTerminalCommandLabels 提取绑定与后台运行命令短名，且报错/被拒调用不覆盖原终端标签", () => {
    const messages: ChatMessage[] = [
      {
        id: "m-1",
        role: "assistant",
        content: "",
        steps: [
          {
            id: "s-0",
            stepIndex: 0,
            model: "claude-sonnet-4-5",
            status: "completed",
            toolCalls: [
              {
                toolUseId: "tu-bg",
                toolName: "terminal_exec",
                arguments: { command: "bun run dev\n--host", background: true },
                output: {
                  content: [{ type: "text", text: "running: terminal_id=term-bg\nready" }],
                  isError: false,
                },
                status: "completed",
              },
              {
                toolUseId: "tu-live",
                toolName: "terminal_exec",
                arguments: { command: "cargo   test   -p terminal-pty" },
                terminalId: "term-live",
                status: "running",
              },
              {
                toolUseId: "tu-denied",
                toolName: "terminal_exec",
                arguments: { terminal_id: "term-bg", command: "rm -rf dist" },
                status: "error",
              },
              {
                toolUseId: "tu-reuse",
                toolName: "terminal_exec",
                arguments: { terminal_id: "term-reused", command: "git status -sb" },
                status: "completed",
              },
            ],
          },
        ],
      },
    ];

    const labels = extractTerminalCommandLabels(messages);
    expect(labels.get("term-bg")).toBe("bun run dev");
    expect(labels.get("term-live")).toBe("cargo test -p terminal-pty");
    expect(labels.get("term-reused")).toBe("git status -sb");
  });
});
