/** 将非负整数补零至至少两位（供时间与时长展示）。 */
export function pad2(value: number): string {
  return String(value).padStart(2, "0");
}

function normalizeDurationMs(ms: number): number {
  return Number.isFinite(ms) ? Math.max(0, ms) : 0;
}

function formatHoursMinutesSeconds(totalSeconds: number): string {
  const hours = Math.floor(totalSeconds / 3600);
  const minutes = Math.floor((totalSeconds % 3600) / 60);
  const seconds = totalSeconds % 60;
  return `${hours}h ${pad2(minutes)}m ${pad2(seconds)}s`;
}

/**
 * 紧凑自适应耗时格式化：
 * `< 1s` 显示 `ms`（如 `420ms`），`< 60s` 显示一位小数秒（如 `18.4s`），
 * `< 1h` 显示分秒（如 `2m 15s`），`>= 1h` 显示时分（如 `1h 05m`）；
 * 统一处理四舍五入进位边界，避免出现 `1000ms`、`60.0s`、`59m 60s` 或 `1h 60m`。
 */
export function formatDuration(ms: number): string {
  const clamped = normalizeDurationMs(ms);
  const roundedMs = Math.round(clamped);
  if (roundedMs < 1000) return `${roundedMs}ms`;

  const tenths = Math.round(clamped / 100);
  if (tenths < 600) return `${(tenths / 10).toFixed(1)}s`;

  const totalSeconds = Math.round(clamped / 1000);
  if (totalSeconds < 3600) {
    const minutes = Math.floor(totalSeconds / 60);
    const seconds = totalSeconds % 60;
    return `${minutes}m ${pad2(seconds)}s`;
  }

  const totalMinutes = Math.round(totalSeconds / 60);
  const hours = Math.floor(totalMinutes / 60);
  const minutes = totalMinutes % 60;
  return `${hours}h ${pad2(minutes)}m`;
}

/**
 * 精确到秒的自适应耗时格式化（供悬浮提示、展开详情与终端超时状态使用）：
 * `< 1h` 与 `formatDuration` 一致，`>= 1h` 保留秒级精度（如 `1h 05m 12s`）。
 */
export function formatExactDuration(ms: number): string {
  const clamped = normalizeDurationMs(ms);
  const totalSeconds = Math.round(clamped / 1000);
  if (totalSeconds < 3600) return formatDuration(clamped);
  return formatHoursMinutesSeconds(totalSeconds);
}

/**
 * 运行中实时秒表格式化（配合 `tabular-nums` 防抖动）：
 * `< 60s` 保留一位小数（如 `0.4s`、`12.3s`），`< 1h` 切为分秒（如 `2m 15s`），
 * `>= 1h` 显示时分秒（如 `1h 05m 12s`）以保持秒级跳动可见。
 */
export function formatLiveDuration(ms: number): string {
  const clamped = normalizeDurationMs(ms);
  const tenths = Math.round(clamped / 100);
  if (tenths < 600) return `${(tenths / 10).toFixed(1)}s`;
  return formatExactDuration(clamped);
}

/** 提取多行文本的首条非空行并裁剪首尾空白；无内容时返回空串。 */
export function firstNonEmptyLine(text: string): string {
  return text.trim().split(/\r?\n/)[0]?.trim() ?? "";
}

export interface BoundedIntOptions {
  min: number;
  max: number;
  fieldLabel: string;
  allowEmpty?: boolean;
}

/** 校验并解析闭区间 `[min, max]` 内的非负整数表单输入。 */
export function parseBoundedIntInput(
  raw: string,
  options: BoundedIntOptions & { allowEmpty: true },
): { ok: true; value: number | null } | { ok: false; message: string };
export function parseBoundedIntInput(
  raw: string,
  options: BoundedIntOptions & { allowEmpty?: false },
): { ok: true; value: number } | { ok: false; message: string };
export function parseBoundedIntInput(
  raw: string,
  options: BoundedIntOptions,
): { ok: true; value: number | null } | { ok: false; message: string } {
  const { min, max, fieldLabel, allowEmpty = false } = options;
  const trimmed = raw.trim();
  if (trimmed === "" && allowEmpty) {
    return { ok: true, value: null };
  }
  const labelPrefix = /[A-Za-z0-9]$/.test(fieldLabel) ? `${fieldLabel} ` : fieldLabel;
  const errorMessage = `${labelPrefix}须为 ${min} 到 ${max} 之间的整数`;
  if (!/^\d+$/.test(trimmed)) {
    return { ok: false, message: errorMessage };
  }
  const parsed = Number(trimmed);
  if (!Number.isSafeInteger(parsed) || parsed < min || parsed > max) {
    return { ok: false, message: errorMessage };
  }
  return { ok: true, value: parsed };
}
