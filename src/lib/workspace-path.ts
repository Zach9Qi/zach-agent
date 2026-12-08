/** 从工作区绝对路径提取末级目录名，兼容 Windows 反斜杠与 POSIX 斜杠，空段回退原路径。 */
export function workspaceBasename(path: string): string {
  const normalized = path.replace(/[\\/]+$/, "");
  if (normalized.length === 0) return path;
  const parts = normalized.split(/[\\/]/);
  return parts[parts.length - 1] || path;
}
