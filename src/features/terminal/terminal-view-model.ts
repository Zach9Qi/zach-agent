import { workspaceBasename } from "@/lib/workspace-path";
import type {
  TerminalRegistryEvent,
  TerminalSessionDto,
  TerminalShellKind,
} from "@/types/ipc-terminal";

import { TERMINAL_FONT_SIZE, TERMINAL_LINE_HEIGHT } from "./terminal-theme";

const MIN_INITIAL_PTY_COLS = 20;
const MAX_INITIAL_PTY_COLS = 500;
const MIN_INITIAL_PTY_ROWS = 5;
const MAX_INITIAL_PTY_ROWS = 200;
const VIEWPORT_HORIZONTAL_PADDING_PX = 14;
const VIEWPORT_VERTICAL_PADDING_PX = 24;
const TERMINAL_FOOTER_HEIGHT_PX = 26;
const XTERM_SCROLLBAR_RESERVE_PX = 14;
const ESTIMATED_MONO_CHAR_WIDTH_RATIO = 0.6;

const SHELL_SHORT_LABELS: Record<TerminalShellKind, string> = {
  pwsh: "pwsh",
  windowsPowerShell: "powershell",
  gitBash: "bash",
  bash: "bash",
  zsh: "zsh",
  sh: "sh",
};

/** 返回终端 shell 的紧凑显示名（用于标签回退与底部状态条）。 */
export function shellShortLabel(shellKind: TerminalShellKind): string {
  return SHELL_SHORT_LABELS[shellKind];
}

function normalizePathForCompare(raw: string): string {
  const unified = raw.trim().replace(/\\/g, "/");
  if (unified.length === 0) return "";
  const stripped = unified.length > 1 ? unified.replace(/\/+$/, "") : unified;
  return /^[A-Za-z]:/.test(stripped) ? stripped.toLowerCase() : stripped;
}

function isSameDirectory(a: string, b: string | null | undefined): boolean {
  if (!b) return false;
  const normA = normalizePathForCompare(a);
  const normB = normalizePathForCompare(b);
  return normA.length > 0 && normA === normB;
}

/** 归并单条终端注册表增量事件到全量终端会话列表。 */
export function applyTerminalRegistryEvent(
  sessions: readonly TerminalSessionDto[],
  event: TerminalRegistryEvent,
): TerminalSessionDto[] {
  switch (event.kind) {
    case "created":
    case "updated": {
      const idx = sessions.findIndex((item) => item.terminalId === event.session.terminalId);
      if (idx === -1) {
        return [...sessions, event.session];
      }
      const next = [...sessions];
      next[idx] = event.session;
      return next;
    }
    case "exited": {
      let changed = false;
      const next = sessions.map((item) => {
        if (item.terminalId !== event.terminalId) return item;
        changed = true;
        return {
          ...item,
          commandState: { kind: "exited" as const, exitCode: event.exitCode },
          awaitingInput: false,
        };
      });
      return changed ? next : [...sessions];
    }
    case "closed":
      return sessions.filter((item) => item.terminalId !== event.terminalId);
  }
}

/**
 * 按当前会话隔离视角筛选可见终端（ADR-0026 已拍板默认值 #4）：
 * - Agent 终端：仅当归属当前会话（activeSessionId !== null && sessionId === activeSessionId）可见；
 * - User 终端：全局（sessionId === undefined）或归属当前会话可见。
 */
export function selectVisibleTerminals(
  sessions: readonly TerminalSessionDto[],
  activeSessionId: string | null,
): TerminalSessionDto[] {
  return sessions.filter((session) => {
    if (session.role === "agent") {
      return activeSessionId !== null && session.sessionId === activeSessionId;
    }
    return (
      session.sessionId === undefined ||
      (activeSessionId !== null && session.sessionId === activeSessionId)
    );
  });
}

/** 当前可见终端是否存在运行中命令或疑似待人工交互状态，用于驱动顶栏 6px 呼吸点。 */
export function hasActiveTerminalActivity(sessions: readonly TerminalSessionDto[]): boolean {
  return sessions.some(
    (session) => session.commandState.kind === "running" || session.awaitingInput,
  );
}

export interface FormatTerminalTabTitleOptions {
  workspaceRoot?: string | null;
  commandLabel?: string | null;
}

/**
 * 推导终端标签语义标题：
 * - Agent 终端优先展示当前/最近命令短名，便于多任务区分；
 * - 若 cwd 与当前会话工作区相同则不重复打印目录名，改展示 shell 简名；
 * - 切入其他目录或未绑定工作区时展示 cwd 末级目录名，空串或盘根回退为 shell 简名。
 */
export function formatTerminalTabTitle(
  session: TerminalSessionDto,
  options?: FormatTerminalTabTitleOptions,
): string {
  const command = options?.commandLabel?.trim() ?? "";
  if (session.role === "agent" && command.length > 0) {
    return command;
  }
  const trimmed = session.cwd.trim();
  if (trimmed.length > 0 && !isSameDirectory(trimmed, options?.workspaceRoot)) {
    const base = workspaceBasename(trimmed);
    if (base.length > 0 && base !== "/" && base !== "\\" && !/^[A-Za-z]:$/.test(base)) {
      return base;
    }
  }
  return SHELL_SHORT_LABELS[session.shellKind];
}

/** 格式化底部状态条展示路径：在当前工作区内优先展示工作区相对路径，否则保留末两级目录。 */
export function formatTerminalFooterPath(
  cwd: string,
  workspaceRoot?: string | null,
): string {
  const trimmed = cwd.trim();
  if (trimmed.length === 0) return "—";

  const normCwd = normalizePathForCompare(trimmed);
  const normRoot = workspaceRoot ? normalizePathForCompare(workspaceRoot) : "";
  if (normRoot.length > 0) {
    const rootBase = workspaceBasename(workspaceRoot ?? "");
    if (normCwd === normRoot) {
      return rootBase || trimmed;
    }
    if (normCwd.startsWith(`${normRoot}/`)) {
      const unifiedCwd = trimmed.replace(/\\/g, "/").replace(/\/+$/, "");
      const rel = unifiedCwd.slice(normRoot.length + 1);
      return rootBase ? `${rootBase}/${rel}` : rel;
    }
  }

  const segments = trimmed
    .replace(/\\/g, "/")
    .split("/")
    .filter((part) => part.length > 0);
  if (segments.length <= 2) return trimmed;
  return `…/${segments.slice(-2).join("/")}`;
}

/** 在当前可见终端集合中解析有效活动标签 ID（原选中项仍存在则保留，否则回退至首项）。 */
export function resolveActiveTerminalId(
  visibleSessions: readonly TerminalSessionDto[],
  selectedTerminalId: string | null,
): string | null {
  if (
    selectedTerminalId !== null &&
    visibleSessions.some((session) => session.terminalId === selectedTerminalId)
  ) {
    return selectedTerminalId;
  }
  return visibleSessions[0]?.terminalId ?? null;
}

/**
 * 按当前工作面板视口尺寸估算新 PTY 的初始行列数（与 XtermViewport 内边距、状态底栏及后端钳位对齐），
 * 减少起壳瞬间的宽度跳变；视口未度量或无效时返回 null 交由后端使用默认尺寸。
 */
export function estimateInitialTerminalSize(
  rect: { width: number; height: number } | null | undefined,
): { cols: number; rows: number } | null {
  if (
    !rect ||
    !Number.isFinite(rect.width) ||
    !Number.isFinite(rect.height) ||
    rect.width <= 0 ||
    rect.height <= 0
  ) {
    return null;
  }
  const contentWidth = rect.width - VIEWPORT_HORIZONTAL_PADDING_PX - XTERM_SCROLLBAR_RESERVE_PX;
  const contentHeight = rect.height - VIEWPORT_VERTICAL_PADDING_PX - TERMINAL_FOOTER_HEIGHT_PX;
  if (contentWidth <= 0 || contentHeight <= 0) {
    return null;
  }
  const rawCols = Math.floor(contentWidth / (TERMINAL_FONT_SIZE * ESTIMATED_MONO_CHAR_WIDTH_RATIO));
  const rawRows = Math.floor(contentHeight / (TERMINAL_FONT_SIZE * TERMINAL_LINE_HEIGHT));
  return {
    cols: Math.min(MAX_INITIAL_PTY_COLS, Math.max(MIN_INITIAL_PTY_COLS, rawCols)),
    rows: Math.min(MAX_INITIAL_PTY_ROWS, Math.max(MIN_INITIAL_PTY_ROWS, rawRows)),
  };
}
