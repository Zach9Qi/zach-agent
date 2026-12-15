import type { IpcError, IpcErrorCode } from "@/types/ipc-common";

const IPC_ERROR_CODES: ReadonlySet<IpcErrorCode> = new Set([
  "INVALID_INPUT",
  "INVALID_WORKSPACE",
  "CONFLICT",
  "MISSING_API_KEY",
  "CREDENTIAL_ERROR",
  "RUN_ALREADY_ACTIVE",
  "PROVIDER_ERROR",
  "STORAGE_ERROR",
  "INTERNAL_ERROR",
]);

export function previewRuntimeUnavailableError(feature: string): IpcError {
  return {
    code: "INTERNAL_ERROR",
    message: `当前为浏览器预览模式，${feature}仅在桌面应用中可用`,
    retryable: false,
  };
}

export function isIpcError(value: unknown): value is IpcError {
  if (typeof value !== "object" || value === null) return false;
  const candidate = value as Record<string, unknown>;
  return (
    typeof candidate.code === "string" &&
    IPC_ERROR_CODES.has(candidate.code as IpcErrorCode) &&
    typeof candidate.message === "string" &&
    typeof candidate.retryable === "boolean"
  );
}

export function normalizeIpcError(error: unknown): IpcError {
  if (isIpcError(error)) return error;
  if (error instanceof Error) {
    return {
      code: "INTERNAL_ERROR",
      message: error.message || "未知错误",
      retryable: false,
    };
  }
  if (typeof error === "string" && error.length > 0) {
    return {
      code: "INTERNAL_ERROR",
      message: error,
      retryable: false,
    };
  }
  if (typeof error === "object" && error !== null) {
    const candidate = error as Record<string, unknown>;
    if (typeof candidate.message === "string" && candidate.message.length > 0) {
      return {
        code:
          typeof candidate.code === "string" &&
          IPC_ERROR_CODES.has(candidate.code as IpcErrorCode)
            ? (candidate.code as IpcErrorCode)
            : "INTERNAL_ERROR",
        message: candidate.message,
        retryable: typeof candidate.retryable === "boolean" ? candidate.retryable : false,
      };
    }
  }
  return {
    code: "INTERNAL_ERROR",
    message: "发生未知错误",
    retryable: false,
  };
}
