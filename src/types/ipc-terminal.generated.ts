// 由 `bun run ipc:sync` 从 crates/runtime-dto 自动生成，不要手改。

export type SetTerminalShellInput = { shell: TerminalShellPreference | null };

export type TerminalAttachInput = { terminalId: string };

export type TerminalCloseInput = { terminalId: string };

export type TerminalCommandState =
  | { "kind": "idle" }
  | { "kind": "running"; commandId: string; startedAtMs: number }
  | { "kind": "exited"; exitCode: number };

export type TerminalCreateInput = { cwd?: string | null; cols?: number | null; rows?: number | null };

export type TerminalCwdTrust = "verified" | "untrusted";

export type TerminalRegistryEvent =
  | { "kind": "created"; session: TerminalSessionDto }
  | { "kind": "updated"; session: TerminalSessionDto }
  | { "kind": "exited"; terminalId: string; exitCode: number }
  | { "kind": "closed"; terminalId: string };

export type TerminalResizeInput = { terminalId: string; cols: number; rows: number };

export type TerminalSessionDto = {
  terminalId: string;
  shellKind: TerminalShellKind;
  cwd: string;
  cwdTrust: TerminalCwdTrust;
  cols: number;
  rows: number;
  commandState: TerminalCommandState;
  alternateScreen: boolean;
  awaitingInput: boolean;
};

export type TerminalShellKind = "pwsh" | "windowsPowerShell" | "gitBash" | "sh" | "bash" | "zsh";

export type TerminalShellOptionDto = {
  id: TerminalShellKind;
  label: string;
  syntax: TerminalShellSyntax;
  available: boolean;
  path: string | null;
};

export type TerminalShellPreference = "pwsh" | "windowsPowerShell" | "gitBash" | "bash" | "zsh";

export type TerminalShellsDto = {
  selected: TerminalShellPreference | null;
  effective: TerminalShellOptionDto | null;
  selectedUnavailable: boolean;
  options: Array<TerminalShellOptionDto>;
};

export type TerminalShellSyntax = "powerShell" | "posix";

export type TerminalSnapshotDto = {
  terminalId: string;
  seq: number;
  cols: number;
  rows: number;
  replayAnsi: string;
};

export type TerminalStreamEvent =
  | { "kind": "data"; seq: number; data: string }
  | { "kind": "exited"; seq: number; exitCode: number };

export type TerminalWriteInput = { terminalId: string; data: string };
