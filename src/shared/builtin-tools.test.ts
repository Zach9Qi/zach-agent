// @vitest-environment node
import BookOpen from "~icons/lucide/book-open";
import FilePen from "~icons/lucide/file-pen";
import FilePlus2 from "~icons/lucide/file-plus-2";
import FileText from "~icons/lucide/file-text";
import FolderOpen from "~icons/lucide/folder-open";
import List from "~icons/lucide/list";
import Search from "~icons/lucide/search";
import Terminal from "~icons/lucide/terminal";
import Wrench from "~icons/lucide/wrench";
import { describe, expect, it } from "vitest";

import { BUILTIN_TOOL_ICONS, getBuiltinToolIcon } from "./builtin-tool-icons";
import {
  asArgRecord,
  BUILTIN_TOOL_META,
  formatBuiltinApprovalTitle,
  formatFileReadRange,
  getBuiltinToolCategory,
  isBuiltinToolName,
  parseEditOps,
} from "./builtin-tools";

describe("builtin-tools 内置工具元数据与入参辅助", () => {
  it("BUILTIN_TOOL_META 完整声明 9 项内置工具并正确映射分类与审批标题", () => {
    expect(Object.keys(BUILTIN_TOOL_META)).toEqual([
      "read",
      "write",
      "edit",
      "grep",
      "find",
      "exec",
      "terminals",
      "load_skill",
      "read_skill_resource",
    ]);
    expect(BUILTIN_TOOL_META.find.label).toBe("查找文件");
    expect(BUILTIN_TOOL_META.grep.label).toBe("搜索内容");
    expect(BUILTIN_TOOL_META.terminals.label).toBe("终端管理");
    expect(BUILTIN_TOOL_META.load_skill.label).toBe("加载技能");
    expect(BUILTIN_TOOL_META.read_skill_resource.label).toBe("读取技能参考");
    expect(formatBuiltinApprovalTitle("find")).toBe("请求查找工作区文件");
    expect(formatBuiltinApprovalTitle("grep")).toBe("请求搜索文件内容");
    expect(formatBuiltinApprovalTitle("exec")).toBe("请求执行终端命令");
    expect(formatBuiltinApprovalTitle("terminals")).toBe("请求查看终端会话");
    expect(formatBuiltinApprovalTitle("load_skill")).toBe("请求加载技能");
    expect(formatBuiltinApprovalTitle("read_skill_resource")).toBe("请求读取技能参考");
    expect(formatBuiltinApprovalTitle("mcp_custom")).toBe("请求执行工具 mcp_custom");
    expect(isBuiltinToolName("write")).toBe(true);
    expect(isBuiltinToolName("load_skill")).toBe(true);
    expect(isBuiltinToolName("read_skill_resource")).toBe(true);
    expect(isBuiltinToolName("mcp_custom")).toBe(false);
    expect(getBuiltinToolCategory("read")).toBe("exploration");
    expect(getBuiltinToolCategory("grep")).toBe("exploration");
    expect(getBuiltinToolCategory("find")).toBe("exploration");
    expect(getBuiltinToolCategory("load_skill")).toBe("exploration");
    expect(getBuiltinToolCategory("read_skill_resource")).toBe("exploration");
    expect(getBuiltinToolCategory("write")).toBe("mutation");
    expect(getBuiltinToolCategory("edit")).toBe("mutation");
    expect(getBuiltinToolCategory("exec")).toBe("terminal");
    expect(getBuiltinToolCategory("terminals")).toBe("terminal");
    expect(getBuiltinToolCategory("mcp_custom")).toBeUndefined();
  });

  it("BUILTIN_TOOL_ICONS 与 getBuiltinToolIcon 统一 9 项图标并区分 write/edit 及技能工具，未知工具兜底 Wrench", () => {
    expect(BUILTIN_TOOL_ICONS).toEqual({
      read: FileText,
      write: FilePlus2,
      edit: FilePen,
      grep: Search,
      find: FolderOpen,
      exec: Terminal,
      terminals: List,
      load_skill: BookOpen,
      read_skill_resource: FileText,
    });
    expect(getBuiltinToolIcon("write")).toBe(FilePlus2);
    expect(getBuiltinToolIcon("edit")).toBe(FilePen);
    expect(getBuiltinToolIcon("load_skill")).toBe(BookOpen);
    expect(getBuiltinToolIcon("read_skill_resource")).toBe(FileText);
    expect(getBuiltinToolIcon("mcp_custom")).toBe(Wrench);
  });

  it("asArgRecord 仅接收普通对象并拒绝 null 与数组", () => {
    expect(asArgRecord({ path: "README.md" })).toEqual({ path: "README.md" });
    expect(asArgRecord(null)).toBeNull();
    expect(asArgRecord(["a"])).toBeNull();
    expect(asArgRecord("raw")).toBeNull();
  });

  it("formatFileReadRange 按默认窗口与 MAX_READ_LIMIT 格式化读取行范围", () => {
    expect(formatFileReadRange({})).toBeUndefined();
    expect(formatFileReadRange({ offset: 0, limit: -5 })).toBeUndefined();
    expect(formatFileReadRange({ offset: 10 })).toBe("第 10–2009 行");
    expect(formatFileReadRange({ limit: 50 })).toBe("第 1–50 行");
    expect(formatFileReadRange({ offset: 20, limit: 5000 })).toBe("第 20–2019 行");
  });

  it("parseEditOps 解析合法 edits 数组并忽略残缺项", () => {
    expect(parseEditOps({})).toEqual([]);
    expect(
      parseEditOps({
        edits: [
          { old: "a", new: "b" },
          { old: "x", new: "y", all: true },
          { old: 123, new: "bad" },
        ],
      }),
    ).toEqual([
      { old: "a", new: "b", all: false },
      { old: "x", new: "y", all: true },
    ]);
  });
});
