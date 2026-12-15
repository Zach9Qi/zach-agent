import type { ErrorCategoryDto, IpcError, IpcErrorCode } from "@/types/ipc-common";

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

const ERROR_CATEGORIES: ReadonlySet<ErrorCategoryDto> = new Set([
  "transient",
  "rate_limited",
  "auth",
  "billing",
  "context_overflow",
  "fatal",
]);

function isValidErrorCategory(value: unknown): value is ErrorCategoryDto {
  return typeof value === "string" && ERROR_CATEGORIES.has(value as ErrorCategoryDto);
}

function isValidRetryAfterMs(value: unknown): value is number {
  return typeof value === "number" && Number.isFinite(value) && value >= 0;
}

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
  if (
    typeof candidate.code !== "string" ||
    !IPC_ERROR_CODES.has(candidate.code as IpcErrorCode) ||
    typeof candidate.message !== "string" ||
    typeof candidate.retryable !== "boolean"
  ) {
    return false;
  }
  if (candidate.category !== undefined && !isValidErrorCategory(candidate.category)) {
    return false;
  }
  if (candidate.retryAfterMs !== undefined && !isValidRetryAfterMs(candidate.retryAfterMs)) {
    return false;
  }
  return true;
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
        ...(isValidErrorCategory(candidate.category) ? { category: candidate.category } : {}),
        ...(isValidRetryAfterMs(candidate.retryAfterMs)
          ? { retryAfterMs: candidate.retryAfterMs }
          : {}),
      };
    }
  }
  return {
    code: "INTERNAL_ERROR",
    message: "发生未知错误",
    retryable: false,
  };
}
