// 与 src-tauri/src/dto/common.rs（serde camelCase）对齐的跨模块通用 IPC DTO 原语。

export type Platform = "macos" | "windows" | "linux";

export type ApprovalRiskLevel = "low" | "medium" | "high";

export type ApprovalDecision = "once" | "always" | "deny";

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
