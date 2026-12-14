/** 从工作区绝对路径提取末级目录名，兼容 Windows 反斜杠与 POSIX 斜杠，空段回退原路径。 */
export function workspaceBasename(path: string): string {
  const normalized = path.replace(/[\\/]+$/, "");
  if (normalized.length === 0) return path;
  const parts = normalized.split(/[\\/]/);
  return parts[parts.length - 1] || path;
}

function isWindowsDrivePath(path: string): boolean {
  return /^[a-zA-Z]:[\\/]/.test(path);
}

function stripVerbatimDrivePrefix(raw: string): string {
  if (raw.startsWith("\\\\?\\") && !/^\\\\\?\\UNC\\/i.test(raw)) {
    const rest = raw.slice(4);
    if (isWindowsDrivePath(rest)) {
      return rest;
    }
  }
  return raw;
}

function normalizeWorkspaceCompareKey(raw: string): string {
  const trimmed = raw.trim();
  if (!trimmed) return "";
  const stripped = stripVerbatimDrivePrefix(trimmed);
  if (isWindowsDrivePath(stripped)) {
    let slashed = stripped.replace(/\\+/g, "/").replace(/\/+/g, "/");
    if (slashed.length > 3) {
      slashed = slashed.replace(/\/+$/, "");
    }
    return slashed.toLowerCase();
  }
  if (stripped.startsWith("\\\\") || stripped.startsWith("//")) {
    const body = stripped.slice(2).replace(/[\\/]+/g, "/").replace(/\/+$/, "");
    return `//${body.toLowerCase()}`;
  }
  const slashed = stripped.replace(/\/+/g, "/");
  return slashed.length > 1 ? slashed.replace(/\/+$/, "") || "/" : slashed;
}

/** 按跨平台语义判断两条工作区路径是否等价（复刻后端 `trust_paths_equivalent` 归并规则）。 */
export function areWorkspacePathsEquivalent(lhs: string, rhs: string): boolean {
  const leftKey = normalizeWorkspaceCompareKey(lhs);
  const rightKey = normalizeWorkspaceCompareKey(rhs);
  return leftKey !== "" && leftKey === rightKey;
}
