/** 键盘漫游列表项最小形状（SegmentedControl 与 Select 共用）。 */
export interface NavigableOption {
  readonly disabled?: boolean;
}

/** 从 `startIndex` 按步长方向循环查找下一项未禁用选项下标；全禁用或空列表返回 -1。 */
export function findNextEnabledIndex(
  options: readonly NavigableOption[],
  startIndex: number,
  direction: 1 | -1,
): number {
  const len = options.length;
  if (len === 0) return -1;
  for (let step = 1; step <= len; step += 1) {
    const idx = (startIndex + direction * step + len) % len;
    if (!options[idx]?.disabled) return idx;
  }
  return -1;
}

/** 查找首个（`fromStart: true`）或末个（`fromStart: false`）未禁用选项下标；无可用项返回 -1。 */
export function findEdgeEnabledIndex(
  options: readonly NavigableOption[],
  fromStart: boolean,
): number {
  if (fromStart) {
    return options.findIndex((opt) => !opt.disabled);
  }
  for (let i = options.length - 1; i >= 0; i -= 1) {
    if (!options[i]?.disabled) return i;
  }
  return -1;
}
