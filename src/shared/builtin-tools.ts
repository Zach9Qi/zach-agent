// 内置受控工具的单一真相源元数据与纯入参解析辅助（零 React/DOM 依赖）：
// 供设置页安全策略草稿、审批卡、工具调用展示器与过程投影共同复用。

import type { BuiltinToolDefaultsDto } from "@/types/ipc-policy";

export interface BuiltinToolMeta {
  readonly key: keyof BuiltinToolDefaultsDto;
  readonly toolName: string;
  readonly label: string;
  readonly approvalTitle: string;
}

export const BUILTIN_TOOLS: readonly BuiltinToolMeta[] = [
  { key: "fileRead", toolName: "file_read", label: "读取文件", approvalTitle: "请求读取文件" },
  { key: "fileList", toolName: "file_list", label: "列举目录", approvalTitle: "请求列出目录" },
  { key: "fileWrite", toolName: "file_write", label: "写入文件", approvalTitle: "请求写入文件" },
  { key: "fileEdit", toolName: "file_edit", label: "编辑文件", approvalTitle: "请求编辑文件" },
  {
    key: "terminalExec",
    toolName: "terminal_exec",
    label: "终端命令",
    approvalTitle: "请求执行终端命令",
  },
  {
    key: "terminalList",
    toolName: "terminal_list",
    label: "列举终端",
    approvalTitle: "请求列举终端列表",
  },
  {
    key: "terminalRead",
    toolName: "terminal_read",
    label: "读取 Agent 终端",
    approvalTitle: "请求读取 Agent 终端输出",
  },
  {
    key: "terminalReadUser",
    toolName: "terminal_read_user",
    label: "读取用户终端",
    approvalTitle: "请求读取用户终端输出",
  },
  {
    key: "terminalInterrupt",
    toolName: "terminal_interrupt",
    label: "中断终端",
    approvalTitle: "请求中断终端任务",
  },
];

const BUILTIN_BY_NAME: ReadonlyMap<string, BuiltinToolMeta> = new Map(
  BUILTIN_TOOLS.map((meta) => [meta.toolName, meta]),
);

// 与 tool-fs（crates/tool-fs/src/lib.rs MAX_READ_LIMIT）保持一致的默认读取窗口与上限。
const DEFAULT_READ_OFFSET = 1;
const DEFAULT_READ_LIMIT = 200;
const MAX_READ_LIMIT = 1000;

/** 返回工具的界面展示名；空值回退为 `emptyFallback`（默认“全部工具”），未知工具名原样返回。 */
export function formatBuiltinToolLabel(
  toolName: string | undefined,
  emptyFallback = "全部工具",
): string {
  if (!toolName) return emptyFallback;
  return BUILTIN_BY_NAME.get(toolName)?.label ?? toolName;
}

/** 返回审批卡标题文案；未知或插件工具统一回落为“请求执行工具 <name>”。 */
export function formatBuiltinApprovalTitle(toolName: string): string {
  return BUILTIN_BY_NAME.get(toolName)?.approvalTitle ?? `请求执行工具 ${toolName}`;
}

/** 将未知工具入参窄化为普通键值对象；非对象或数组返回 null。 */
export function asArgRecord(args: unknown): Record<string, unknown> | null {
  return typeof args === "object" && args !== null && !Array.isArray(args)
    ? (args as Record<string, unknown>)
    : null;
}

function readPositiveInt(record: Record<string, unknown>, key: string): number | undefined {
  const value = record[key];
  return typeof value === "number" && Number.isInteger(value) && value >= 1 ? value : undefined;
}

/** 根据 `file_read` 入参的 `offset`/`limit` 生成“第 X–Y 行”说明；均未传正整数时返回 undefined。 */
export function formatFileReadRange(record: Record<string, unknown>): string | undefined {
  const offset = readPositiveInt(record, "offset");
  const limit = readPositiveInt(record, "limit");
  if (offset === undefined && limit === undefined) return undefined;
  const start = offset ?? DEFAULT_READ_OFFSET;
  const end = start + Math.min(limit ?? DEFAULT_READ_LIMIT, MAX_READ_LIMIT) - 1;
  return `第 ${start}–${end} 行`;
}
