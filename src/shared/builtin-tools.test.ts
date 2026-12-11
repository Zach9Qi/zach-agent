// @vitest-environment node
import { describe, expect, it } from "vitest";

import {
  asArgRecord,
  BUILTIN_TOOLS,
  formatBuiltinApprovalTitle,
  formatBuiltinToolLabel,
  formatFileReadRange,
} from "./builtin-tools";

describe("builtin-tools 内置工具元数据与入参辅助", () => {
  it("BUILTIN_TOOLS 完整声明 9 项内置工具并正确映射标签与审批标题", () => {
    expect(BUILTIN_TOOLS.map((tool) => tool.toolName)).toEqual([
      "file_read",
      "file_list",
      "file_write",
      "file_edit",
      "terminal_exec",
      "terminal_list",
      "terminal_read",
      "terminal_read_user",
      "terminal_interrupt",
    ]);
    expect(formatBuiltinToolLabel("file_list")).toBe("列举目录");
    expect(formatBuiltinToolLabel("terminal_read_user")).toBe("读取用户终端");
    expect(formatBuiltinToolLabel(undefined)).toBe("全部工具");
    expect(formatBuiltinToolLabel("mcp_custom")).toBe("mcp_custom");
    expect(formatBuiltinApprovalTitle("file_list")).toBe("请求列出目录");
    expect(formatBuiltinApprovalTitle("terminal_exec")).toBe("请求执行终端命令");
    expect(formatBuiltinApprovalTitle("terminal_read_user")).toBe("请求读取用户终端输出");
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
    expect(formatFileReadRange({ offset: 10 })).toBe("第 10–209 行");
    expect(formatFileReadRange({ limit: 50 })).toBe("第 1–50 行");
    expect(formatFileReadRange({ offset: 20, limit: 5000 })).toBe("第 20–1019 行");
  });
});
