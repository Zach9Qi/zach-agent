import { describe, expect, it } from "vitest";

import { parseTerminalOutput } from "./terminal-output";

describe("parseTerminalOutput", () => {
  it("区分 exit 0、非 0 退出码、timeout、截断溢写，格式不符返回 null", () => {
    expect(parseTerminalOutput("exit 0")).toEqual({ status: { kind: "exit", code: 0 } });
    expect(parseTerminalOutput("exit -1073741510\nfatal error\n")).toEqual({
      status: { kind: "exit", code: -1073741510 },
      stdout: "fatal error",
    });
    expect(parseTerminalOutput("timeout 30000ms\npartial line\n")).toEqual({
      status: { kind: "timeout", ms: 30000 },
      stdout: "partial line",
    });
    expect(parseTerminalOutput("exit 0\nhead-1\n[truncated: 1024B omitted]\ntail-1\n")).toEqual({
      status: { kind: "exit", code: 0 },
      stdout: "head-1\n…\ntail-1",
      truncatedNotice: "[truncated: 1024B omitted]",
    });
    expect(parseTerminalOutput("line 1\nline 2")).toBeNull();
  });
});
