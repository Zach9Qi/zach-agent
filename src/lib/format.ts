/** 将非负整数补零至至少两位（供时间与时长展示）。 */
export function pad2(value: number): string {
  return String(value).padStart(2, "0");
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
