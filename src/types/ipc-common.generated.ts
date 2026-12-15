// 由 `bun run ipc:sync` 从 crates/runtime-dto 自动生成，不要手改。

import type { TerminalShellKind } from "./ipc-terminal.generated";

export type ApprovalDecision =
  | { "kind": "approve_once" }
  | { "kind": "approve_and_remember"; optionId: string; scope: RememberScope }
  | { "kind": "deny"; feedback?: string | null };

export type ApprovalMode = "read_only" | "auto_edit" | "full_auto";

export type ErrorCategoryDto =
  | "transient"
  | "rate_limited"
  | "auth"
  | "billing"
  | "context_overflow"
  | "fatal";

export type IpcError = {
  code: IpcErrorCode;
  message: string;
  retryable: boolean;
  category?: ErrorCategoryDto;
  retryAfterMs?: number;
};

export type IpcErrorCode =
  | "INVALID_INPUT"
  | "INVALID_WORKSPACE"
  | "CONFLICT"
  | "MISSING_API_KEY"
  | "CREDENTIAL_ERROR"
  | "RUN_ALREADY_ACTIVE"
  | "PROVIDER_ERROR"
  | "STORAGE_ERROR"
  | "INTERNAL_ERROR";

export type PathAccessKind = "read" | "write";

export type PlatformDto = "macos" | "windows" | "linux";

export type RememberOption = { optionId: string; label: string; payload: RememberPayload };

export type RememberPayload =
  | { "kind": "command_prefix"; shell: TerminalShellKind; prefix: Array<string> }
  | { "kind": "external_directory"; canonicalDir: string; access: PathAccessKind }
  | { "kind": "tool"; toolName: string };

export type RememberScope = "session" | "workspace";
