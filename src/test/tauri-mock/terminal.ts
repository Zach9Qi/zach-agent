// 终端 shell 偏好与内置真 PTY 终端 7 项命令控制器（对齐 pty_ops.rs 与 terminal_ops.rs）。

import type { IpcError } from "../../types/ipc-common";
import type {
  SetTerminalShellInput,
  TerminalAttachInput,
  TerminalCloseInput,
  TerminalCreateInput,
  TerminalRegistryEvent,
  TerminalResizeInput,
  TerminalSessionDto,
  TerminalShellsDto,
  TerminalSnapshotDto,
  TerminalStreamEvent,
  TerminalWriteInput,
} from "../../types/ipc-terminal";
import {
  cloneTerminalShells,
  invalidInput,
  parseChannelToken,
  resolveAutoShellOption,
  validateWorkspacePath,
} from "./defaults";
import type { MockRuntimeContext } from "./types";

export interface TerminalController {
  getTerminalShells: () => Promise<TerminalShellsDto>;
  setTerminalShell: (input: SetTerminalShellInput | undefined) => Promise<TerminalShellsDto>;
  watchStatus: (onStatus: unknown) => Promise<TerminalSessionDto[]>;
  listSessions: () => Promise<TerminalSessionDto[]>;
  create: (input: TerminalCreateInput | undefined) => Promise<TerminalSessionDto>;
  attach: (input: TerminalAttachInput | undefined, onData: unknown) => Promise<TerminalSnapshotDto>;
  writeInput: (input: TerminalWriteInput | undefined) => Promise<void>;
  resize: (input: TerminalResizeInput | undefined) => Promise<void>;
  close: (input: TerminalCloseInput | undefined) => Promise<void>;
  emitData: (terminalId: string, data: string) => void;
  emitExited: (terminalId: string, exitCode: number) => void;
  emitRegistryEvent: (event: TerminalRegistryEvent) => void;
}

function cloneTerminal(term: TerminalSessionDto): TerminalSessionDto {
  return { ...term, commandState: { ...term.commandState } };
}

function terminalBasename(cwd: string): string {
  const trimmed = cwd.replace(/[\\/]+$/, "");
  const parts = trimmed.split(/[\\/]/);
  return parts[parts.length - 1] || trimmed || "~";
}

function buildZshPrompt(cwd: string): string {
  const dir = terminalBasename(cwd);
  return `\x1b[1;32m➜\x1b[0m  \x1b[36m${dir}\x1b[0m \x1b[90mgit:(\x1b[31mmain\x1b[90m)\x1b[0m `;
}

/** 对齐 `pty_ops.rs#validate_terminal_cwd`：显式 cwd 须为本地绝对目录，非法时返回 `INVALID_INPUT`。 */
function validateTerminalCwd(
  raw: string,
  invalidWorkspaces: ReadonlySet<string>,
): { ok: true; value: string } | { ok: false; error: IpcError } {
  const wsErr = validateWorkspacePath(raw, invalidWorkspaces);
  if (wsErr) {
    return { ok: false, error: invalidInput(wsErr.message) };
  }
  return { ok: true, value: raw.trim() };
}

function isPositiveDim(value: number): boolean {
  return Number.isInteger(value) && value >= 1 && value <= 65_535;
}

export function createTerminalController(ctx: MockRuntimeContext): TerminalController {
  const terminals = new Map<string, TerminalSessionDto>();
  const terminalReplays = new Map<string, string>();
  const terminalSeqs = new Map<string, number>();
  const terminalLineBuffers = new Map<string, string>();
  const terminalStatusChannelIds = new Set<number>();
  const terminalAttachChannelIds = new Map<string, Set<number>>();

  for (const term of ctx.config.initialTerminals ?? []) {
    terminals.set(term.terminalId, cloneTerminal(term));
    terminalReplays.set(term.terminalId, ctx.config.initialTerminalReplay?.[term.terminalId] ?? "");
    terminalSeqs.set(term.terminalId, 1);
    terminalLineBuffers.set(term.terminalId, "");
  }
  let terminalCounter = terminals.size;

  function broadcastRegistry(event: TerminalRegistryEvent): void {
    const payload =
      event.kind === "created" || event.kind === "updated"
        ? { ...event, session: cloneTerminal(event.session) }
        : { ...event };
    for (const chId of terminalStatusChannelIds) {
      ctx.pushPacket(chId, { message: payload });
    }
  }

  function emitData(terminalId: string, data: string): void {
    if (!terminals.has(terminalId)) return;
    const nextSeq = (terminalSeqs.get(terminalId) ?? 0) + 1;
    terminalSeqs.set(terminalId, nextSeq);
    terminalReplays.set(terminalId, (terminalReplays.get(terminalId) ?? "") + data);
    const event: TerminalStreamEvent = { kind: "data", seq: nextSeq, data };
    for (const chId of terminalAttachChannelIds.get(terminalId) ?? []) {
      ctx.pushPacket(chId, { message: event });
    }
  }

  function emitExited(terminalId: string, exitCode: number): void {
    const existing = terminals.get(terminalId);
    if (!existing) return;
    const updated: TerminalSessionDto = {
      ...existing,
      commandState: { kind: "exited", exitCode },
      awaitingInput: false,
    };
    terminals.set(terminalId, updated);
    const nextSeq = (terminalSeqs.get(terminalId) ?? 0) + 1;
    terminalSeqs.set(terminalId, nextSeq);
    const streamEv: TerminalStreamEvent = { kind: "exited", seq: nextSeq, exitCode };
    for (const chId of terminalAttachChannelIds.get(terminalId) ?? []) {
      ctx.pushPacket(chId, { message: streamEv });
    }
    broadcastRegistry({ kind: "exited", terminalId, exitCode });
  }

  function emitRegistryEvent(event: TerminalRegistryEvent): void {
    if (event.kind === "created" || event.kind === "updated") {
      const cloned = cloneTerminal(event.session);
      terminals.set(cloned.terminalId, cloned);
      if (!terminalReplays.has(cloned.terminalId)) {
        terminalReplays.set(cloned.terminalId, buildZshPrompt(cloned.cwd));
        terminalSeqs.set(cloned.terminalId, 1);
        terminalLineBuffers.set(cloned.terminalId, "");
      }
    } else if (event.kind === "closed") {
      terminals.delete(event.terminalId);
      terminalReplays.delete(event.terminalId);
      terminalSeqs.delete(event.terminalId);
      terminalLineBuffers.delete(event.terminalId);
      terminalAttachChannelIds.delete(event.terminalId);
    } else if (event.kind === "exited") {
      emitExited(event.terminalId, event.exitCode);
      return;
    }
    broadcastRegistry(event);
  }

  return {
    getTerminalShells: () => Promise.resolve(cloneTerminalShells(ctx.terminalShells)),

    setTerminalShell(input) {
      if (!input || !("shell" in input)) {
        return Promise.reject(invalidInput("缺少 shell 参数"));
      }
      if (input.shell === null) {
        ctx.terminalShells = {
          ...ctx.terminalShells,
          selected: null,
          effective: resolveAutoShellOption(ctx.status.platform, ctx.terminalShells.options),
          selectedUnavailable: false,
        };
        return Promise.resolve(cloneTerminalShells(ctx.terminalShells));
      }
      const matched = ctx.terminalShells.options.find(
        (o) => o.id === input.shell && o.available,
      );
      if (!matched) {
        return Promise.reject(
          invalidInput(`终端 shell \`${input.shell}\` 不可用或不适用于当前操作系统`),
        );
      }
      ctx.terminalShells = {
        ...ctx.terminalShells,
        selected: input.shell,
        effective: { ...matched },
        selectedUnavailable: false,
      };
      return Promise.resolve(cloneTerminalShells(ctx.terminalShells));
    },

    watchStatus(onStatus) {
      const { id } = parseChannelToken(onStatus);
      terminalStatusChannelIds.add(id);
      return Promise.resolve([...terminals.values()].map(cloneTerminal));
    },

    listSessions: () => Promise.resolve([...terminals.values()].map(cloneTerminal)),

    create(rawInput) {
      if (ctx.config.terminalCreateError) {
        return Promise.reject(ctx.config.terminalCreateError);
      }
      const input = rawInput ?? {};
      if (
        (input.cols !== undefined && input.cols !== null && !isPositiveDim(input.cols)) ||
        (input.rows !== undefined && input.rows !== null && !isPositiveDim(input.rows))
      ) {
        return Promise.reject(invalidInput("终端列数与行数必须大于 0"));
      }
      const defaultCwd =
        ctx.status.platform === "windows" ? "C:\\Users\\demo\\zach-agent" : "/Users/demo/zach-agent";
      let cwd = defaultCwd;
      if (input.cwd !== undefined && input.cwd !== null) {
        const cwdRes = validateTerminalCwd(input.cwd, ctx.invalidWorkspaces);
        if (!cwdRes.ok) return Promise.reject(cwdRes.error);
        cwd = cwdRes.value;
      }
      const effectiveShell = ctx.terminalShells.effective;
      if (!effectiveShell) {
        return Promise.reject({
          code: "INTERNAL_ERROR",
          message: "当前系统未检测到可用的终端 shell",
          retryable: false,
        });
      }
      const terminalId = `term-${++terminalCounter}`;
      const session: TerminalSessionDto = {
        terminalId,
        shellKind: effectiveShell.id,
        cwd,
        cwdTrust: "verified",
        cols: input.cols ?? 80,
        rows: input.rows ?? 24,
        commandState: { kind: "idle" },
        alternateScreen: false,
        awaitingInput: false,
      };
      terminals.set(terminalId, session);
      terminalSeqs.set(terminalId, 1);
      terminalReplays.set(terminalId, buildZshPrompt(cwd));
      terminalLineBuffers.set(terminalId, "");
      broadcastRegistry({ kind: "created", session });
      return Promise.resolve(cloneTerminal(session));
    },

    attach(input, onData) {
      if (!input?.terminalId || !terminals.has(input.terminalId)) {
        return Promise.reject(invalidInput(`终端 \`${input?.terminalId ?? ""}\` 不存在`));
      }
      const { id } = parseChannelToken(onData);
      const set = terminalAttachChannelIds.get(input.terminalId) ?? new Set<number>();
      set.add(id);
      terminalAttachChannelIds.set(input.terminalId, set);
      const term = terminals.get(input.terminalId);
      return Promise.resolve({
        terminalId: input.terminalId,
        seq: terminalSeqs.get(input.terminalId) ?? 1,
        cols: term?.cols ?? 80,
        rows: term?.rows ?? 24,
        replayAnsi: terminalReplays.get(input.terminalId) ?? "",
      });
    },

    writeInput(input) {
      if (!input?.terminalId || !terminals.has(input.terminalId)) {
        return Promise.reject(invalidInput(`终端 \`${input?.terminalId ?? ""}\` 不存在`));
      }
      if (new TextEncoder().encode(input.data).length > 16384) {
        return Promise.reject(invalidInput("单次终端输入超过上限 16384 字节"));
      }
      const term = terminals.get(input.terminalId);
      if (!term) return Promise.resolve(undefined);
      if (input.data === "\x03") {
        terminalLineBuffers.set(input.terminalId, "");
        emitData(input.terminalId, `^C\r\n${buildZshPrompt(term.cwd)}`);
        return Promise.resolve(undefined);
      }
      let line = terminalLineBuffers.get(input.terminalId) ?? "";
      let echo = "";
      for (const ch of input.data) {
        if (ch === "\r" || ch === "\n") {
          const cmd = line.trim();
          line = "";
          echo += "\r\n";
          if (cmd.startsWith("echo ")) {
            echo += `${cmd.slice(5)}\r\n`;
          } else if (cmd === "pwd") {
            echo += `${term.cwd}\r\n`;
          } else if (cmd.length > 0) {
            echo += `\x1b[32m✓\x1b[0m ${cmd}\r\n`;
          }
          echo += buildZshPrompt(term.cwd);
        } else if (ch === "\x7f" || ch === "\b") {
          if (line.length > 0) {
            line = line.slice(0, -1);
            echo += "\b \b";
          }
        } else if (ch === "\x1b") {
          // ESC 按键本身不回显可见文本
        } else {
          line += ch;
          echo += ch;
        }
      }
      terminalLineBuffers.set(input.terminalId, line);
      if (echo.length > 0) {
        emitData(input.terminalId, echo);
      }
      return Promise.resolve(undefined);
    },

    resize(input) {
      if (!input?.terminalId || !terminals.has(input.terminalId)) {
        return Promise.reject(invalidInput(`终端 \`${input?.terminalId ?? ""}\` 不存在`));
      }
      if (!isPositiveDim(input.cols) || !isPositiveDim(input.rows)) {
        return Promise.reject(invalidInput("终端列数与行数必须大于 0"));
      }
      const term = terminals.get(input.terminalId);
      if (term) {
        terminals.set(input.terminalId, { ...term, cols: input.cols, rows: input.rows });
      }
      return Promise.resolve(undefined);
    },

    close(input) {
      if (!input?.terminalId || !terminals.has(input.terminalId)) {
        return Promise.reject(invalidInput(`终端 \`${input?.terminalId ?? ""}\` 不存在`));
      }
      terminals.delete(input.terminalId);
      terminalReplays.delete(input.terminalId);
      terminalSeqs.delete(input.terminalId);
      terminalLineBuffers.delete(input.terminalId);
      terminalAttachChannelIds.delete(input.terminalId);
      broadcastRegistry({ kind: "closed", terminalId: input.terminalId });
      return Promise.resolve(undefined);
    },

    emitData,
    emitExited,
    emitRegistryEvent,
  };
}
