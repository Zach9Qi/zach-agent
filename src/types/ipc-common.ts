// 与 crates/agent-core/src/ir.rs 及 crates/agent-runtime/src/dto/{common,approval}.rs 对齐的跨模块通用 IPC DTO 原语。

import type { TerminalShellKind } from "./ipc-terminal";

export type Platform = "macos" | "windows" | "linux";

export type ApprovalMode = "read_only" | "auto_edit" | "full_auto";

export type PathAccessKind = "read" | "write";

export type RememberScope = "session" | "workspace";

export type RememberPayload =
  | { kind: "command_prefix"; shell: TerminalShellKind; prefix: string[] }
  | { kind: "external_directory"; canonicalDir: string; access: PathAccessKind }
  | { kind: "tool"; toolName: string };

export interface RememberOption {
  optionId: string;
  label: string;
  payload: RememberPayload;
}

export type ApprovalDecision =
  | { kind: "approve_once" }
  | { kind: "approve_and_remember"; optionId: string; scope: RememberScope }
  | { kind: "deny"; feedback?: string | null };

export type IpcErrorCode =
  | "INVALID_INPUT"
  | "INVALID_WORKSPACE"
  | "MISSING_API_KEY"
  | "CREDENTIAL_ERROR"
  | "RUN_ALREADY_ACTIVE"
  | "PROVIDER_ERROR"
  | "STORAGE_ERROR"
  | "INTERNAL_ERROR";

export interface IpcError {
  code: IpcErrorCode;
  message: string;
  retryable: boolean;
}
