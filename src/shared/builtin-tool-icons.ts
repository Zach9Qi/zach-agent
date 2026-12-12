// 内置受控工具的统一图标映射（单一真相源）：明确区分写入（FilePlus2）与局部编辑（FilePen），
// 供设置页、审批卡与时间轴展示器共同复用，未知或插件工具统一兜底 Wrench。

import {
  FilePen,
  FilePlus2,
  FileText,
  FolderOpen,
  List,
  Search,
  Terminal,
  Wrench,
  type LucideIcon,
} from "lucide-react";

import { isBuiltinToolName, type BuiltinToolName } from "./builtin-tools";

export const BUILTIN_TOOL_ICONS: Readonly<Record<BuiltinToolName, LucideIcon>> = {
  read: FileText,
  write: FilePlus2,
  edit: FilePen,
  grep: Search,
  find: FolderOpen,
  exec: Terminal,
  terminals: List,
};

export function getBuiltinToolIcon(toolName: string): LucideIcon {
  return isBuiltinToolName(toolName) ? BUILTIN_TOOL_ICONS[toolName] : Wrench;
}
