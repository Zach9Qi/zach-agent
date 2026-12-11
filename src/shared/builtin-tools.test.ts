// @vitest-environment node
import { describe, expect, it } from "vitest";

import {
  asArgRecord,
  BUILTIN_TOOLS,
  formatBuiltinApprovalTitle,
  formatBuiltinToolLabel,
  formatFileReadRange,
  parseEditOps,
} from "./builtin-tools";

describe("builtin-tools 内置工具元数据与入参辅助", () => {
  it("BUILTIN_TOOLS 完整声明 7 项内置工具并正确映射标签与审批标题", () => {
    expect(BUILTIN_TOOLS.map((tool) => tool.toolName)).toEqual([
      "read",
      "write",
      "edit",
      "grep",
      "find",
      "exec",
      "terminals",
    ]);
    expect(formatBuiltinToolLabel("find")).toBe("查找文件");
    expect(formatBuiltinToolLabel("grep")).toBe("搜索内容");
    expect(formatBuiltinToolLabel("terminals")).toBe("终端管理");
    expect(formatBuiltinToolLabel(undefined)).toBe("全部工具");
    expect(formatBuiltinToolLabel("mcp_custom")).toBe("mcp_custom");
    expect(formatBuiltinApprovalTitle("find")).toBe("请求查找工作区文件");
    expect(formatBuiltinApprovalTitle("grep")).toBe("请求搜索文件内容");
    expect(formatBuiltinApprovalTitle("exec")).toBe("请求执行终端命令");
    expect(formatBuiltinApprovalTitle("terminals")).toBe("请求查看终端会话");
    expect(formatBuiltinApprovalTitle("mcp_custom")).toBe("请求执行工具 mcp_custom");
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
