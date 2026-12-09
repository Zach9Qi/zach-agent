// 与 src-tauri/src/dto/terminal.rs（serde camelCase）及 ADR-0022 第 7 节对齐的受控终端 shell IPC DTO。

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
