// 内置受控工具的统一图标映射（单一真相源）：明确区分写入（FilePlus2）与局部编辑（FilePen），
// 供设置页、审批卡与时间轴展示器共同复用，未知或插件工具统一兜底 Wrench。

import BookOpen from "~icons/lucide/book-open";
import FilePen from "~icons/lucide/file-pen";
import FilePlus2 from "~icons/lucide/file-plus-2";
import FileText from "~icons/lucide/file-text";
import FolderOpen from "~icons/lucide/folder-open";
import List from "~icons/lucide/list";
import Search from "~icons/lucide/search";
import Terminal from "~icons/lucide/terminal";
import Wrench from "~icons/lucide/wrench";

import type { IconComponent } from "@/lib/icon-types";

import { isBuiltinToolName, type BuiltinToolName } from "./builtin-tools";

export const BUILTIN_TOOL_ICONS: Readonly<Record<BuiltinToolName, IconComponent>> = {
  read: FileText,
  write: FilePlus2,
  edit: FilePen,
  grep: Search,
  find: FolderOpen,
  exec: Terminal,
  terminals: List,
  load_skill: BookOpen,
  read_skill_resource: FileText,
};

export function getBuiltinToolIcon(toolName: string): IconComponent {
  return isBuiltinToolName(toolName) ? BUILTIN_TOOL_ICONS[toolName] : Wrench;
}
