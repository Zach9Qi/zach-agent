// 与 crates/agent-runtime/src/dto/terminal.rs（serde camelCase）及 ADR-0022/0026 对齐的终端 IPC DTO。

export type TerminalShellPreference = "pwsh" | "windowsPowerShell" | "gitBash" | "bash" | "zsh";

export type TerminalShellKind = TerminalShellPreference | "sh";

export type TerminalShellSyntax = "powerShell" | "posix";

export interface TerminalShellOptionDto {
  id: TerminalShellKind;
  label: string;
  syntax: TerminalShellSyntax;
  available: boolean;
  path: string | null;
}

export interface TerminalShellsDto {
  selected: TerminalShellPreference | null;
  effective: TerminalShellOptionDto | null;
  selectedUnavailable: boolean;
  options: TerminalShellOptionDto[];
}

export interface SetTerminalShellInput {
  shell: TerminalShellPreference | null;
}

export type TerminalRole = "user" | "agent";

export type TerminalCwdTrust = "verified" | "untrusted";

export type TerminalCommandState =
  | { kind: "idle" }
  | { kind: "running"; commandId: string; startedAtMs: number }
  | { kind: "exited"; exitCode: number };

export interface TerminalSessionDto {
  terminalId: string;
  sessionId?: string;
  role: TerminalRole;
  shellKind: TerminalShellKind;
  cwd: string;
  cwdTrust: TerminalCwdTrust;
  cols: number;
  rows: number;
  commandState: TerminalCommandState;
  alternateScreen: boolean;
  awaitingInput: boolean;
}

export interface TerminalSnapshotDto {
  terminalId: string;
  seq: number;
  cols: number;
  rows: number;
  replayAnsi: string;
}

export type TerminalStreamEvent =
  | { kind: "data"; seq: number; data: string }
  | { kind: "exited"; seq: number; exitCode: number };

export type TerminalRegistryEvent =
  | { kind: "created"; session: TerminalSessionDto }
  | { kind: "updated"; session: TerminalSessionDto }
  | { kind: "exited"; terminalId: string; exitCode: number }
  | { kind: "closed"; terminalId: string };

export interface TerminalCreateInput {
  sessionId?: string | null;
  cwd?: string | null;
  cols?: number | null;
  rows?: number | null;
}

export interface TerminalAttachInput {
  terminalId: string;
}

export interface TerminalWriteInput {
  terminalId: string;
  data: string;
}

export interface TerminalResizeInput {
  terminalId: string;
  cols: number;
  rows: number;
}

export interface TerminalCloseInput {
  terminalId: string;
}

export interface TerminalListInput {
  sessionId?: string | null;
}
