// 终端 shell 偏好与内置终端 7 项命令的薄命令 stub。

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
import { cloneDto, invalidInput, parseChannelToken, resolveAutoShellOption } from "./defaults";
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

export function createTerminalController(ctx: MockRuntimeContext): TerminalController {
  const terminals = new Map<string, TerminalSessionDto>();
  const terminalReplays = new Map<string, string>();
  const terminalSeqs = new Map<string, number>();
  const terminalStatusChannelIds = new Set<number>();
  const terminalAttachChannelIds = new Map<string, Set<number>>();

  for (const term of ctx.config.initialTerminals ?? []) {
    terminals.set(term.terminalId, cloneDto(term));
    terminalReplays.set(term.terminalId, ctx.config.initialTerminalReplay?.[term.terminalId] ?? "");
    terminalSeqs.set(term.terminalId, 1);
  }
  let terminalCounter = terminals.size;

  function broadcastRegistry(event: TerminalRegistryEvent): void {
    const payload = cloneDto(event);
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
    terminals.set(terminalId, { ...existing, commandState: { kind: "exited", exitCode }, awaitingInput: false });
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
      const cloned = cloneDto(event.session);
      terminals.set(cloned.terminalId, cloned);
      if (!terminalReplays.has(cloned.terminalId)) {
        terminalReplays.set(cloned.terminalId, "");
        terminalSeqs.set(cloned.terminalId, 1);
      }
    } else if (event.kind === "closed") {
      terminals.delete(event.terminalId);
      terminalReplays.delete(event.terminalId);
      terminalSeqs.delete(event.terminalId);
      terminalAttachChannelIds.delete(event.terminalId);
    } else if (event.kind === "exited") {
      emitExited(event.terminalId, event.exitCode);
      return;
    }
    broadcastRegistry(event);
  }

  return {
    getTerminalShells: () => Promise.resolve(cloneDto(ctx.terminalShells)),

    setTerminalShell(input) {
      if (!input || !("shell" in input)) return Promise.reject(invalidInput("缺少 shell 参数"));
      if (input.shell === null) {
        ctx.terminalShells = {
          ...ctx.terminalShells,
          selected: null,
          effective: resolveAutoShellOption(ctx.status.platform, ctx.terminalShells.options),
          selectedUnavailable: false,
        };
        return Promise.resolve(cloneDto(ctx.terminalShells));
      }
      const matched = ctx.terminalShells.options.find((o) => o.id === input.shell && o.available);
      if (!matched) return Promise.reject(invalidInput(`终端 shell \`${input.shell}\` 不可用`));
      ctx.terminalShells = {
        ...ctx.terminalShells,
        selected: input.shell,
        effective: { ...matched },
        selectedUnavailable: false,
      };
      return Promise.resolve(cloneDto(ctx.terminalShells));
    },

    watchStatus(onStatus) {
      const { id } = parseChannelToken(onStatus);
      terminalStatusChannelIds.add(id);
      return Promise.resolve([...terminals.values()].map(cloneDto));
    },

    listSessions: () => Promise.resolve([...terminals.values()].map(cloneDto)),

    create(rawInput) {
      if (ctx.config.terminalCreateError) return Promise.reject(ctx.config.terminalCreateError);
      const input = rawInput ?? {};
      const defaultCwd =
        ctx.status.platform === "windows" ? "C:\\Users\\demo\\zach-agent" : "/Users/demo/zach-agent";
      const cwd = input.cwd?.trim() || defaultCwd;
      const effectiveShell = ctx.terminalShells.effective;
      if (!effectiveShell) {
        return Promise.reject({ code: "INTERNAL_ERROR", message: "无可用终端 shell", retryable: false });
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
      terminalReplays.set(terminalId, "");
      broadcastRegistry({ kind: "created", session });
      return Promise.resolve(cloneDto(session));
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

    writeInput: () => Promise.resolve(undefined),

    resize(input) {
      const term = input?.terminalId ? terminals.get(input.terminalId) : undefined;
      if (term && input) {
        terminals.set(input.terminalId, { ...term, cols: input.cols, rows: input.rows });
      }
      return Promise.resolve(undefined);
    },

    close(input) {
      if (!input?.terminalId) return Promise.resolve(undefined);
      terminals.delete(input.terminalId);
      terminalReplays.delete(input.terminalId);
      terminalSeqs.delete(input.terminalId);
      terminalAttachChannelIds.delete(input.terminalId);
      broadcastRegistry({ kind: "closed", terminalId: input.terminalId });
      return Promise.resolve(undefined);
    },

    emitData,
    emitExited,
    emitRegistryEvent,
  };
}
