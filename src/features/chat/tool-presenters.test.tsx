import { fireEvent, render, screen } from "@testing-library/react";
import { FilePen, FileText, FolderOpen, Terminal, Wrench } from "lucide-react";
import { afterEach, describe, expect, it, vi } from "vitest";

import type { Platform } from "@/types/ipc-common";
import type { TimelineToolCall, TimelineToolCallStatus } from "@/types/ui-chat";

import { parseTerminalOutput } from "./timeline/terminal-output";
import { InlineTerminalDetail, TerminalLiveOutput } from "./timeline/tool-details";
import { presentTool } from "./timeline/tool-presenters";

function call(
  toolName: string,
  args: unknown,
  extra: {
    output?: string;
    displayText?: string;
    isError?: boolean;
    status?: TimelineToolCallStatus;
  } = {},
): TimelineToolCall {
  const status = extra.status ?? (extra.isError ? "error" : "completed");
  return {
    toolUseId: "tu",
    toolName,
    arguments: args,
    status,
    ...(extra.output !== undefined
      ? {
          output: {
            content: [{ type: "text", text: extra.output }],
            isError: extra.isError ?? false,
            ...(extra.displayText !== undefined ? { displayText: extra.displayText } : {}),
          },
        }
      : {}),
  };
}

function inline(toolCall: TimelineToolCall) {
  const { icon, action, target, runningLabel } = presentTool(toolCall);
  return { icon, action, target, runningLabel };
}

function renderDetail(
  toolCall: TimelineToolCall,
  workspaceRoot?: string | null,
  platform?: Platform | null,
) {
  return render(
    <section aria-label="详情">
      {presentTool(toolCall, { workspaceRoot, platform }).detail}
    </section>,
  );
}

afterEach(() => {
  vi.restoreAllMocks();
});

describe("presentTool 行内（折叠态）", () => {
  it("file_read：读取 + path；offset/limit 派生 第 A–B 行，缺省取 1 与 200，limit 超过 1000 按 1000 截取", () => {
    expect(inline(call("file_read", { path: "src/main.tsx" }))).toEqual({
      icon: FileText,
      action: "读取",
      target: "src/main.tsx",
      runningLabel: "正在读取 src/main.tsx",
    });
    expect(presentTool(call("file_read", { path: "a.ts", offset: 1, limit: 200 })).target).toBe("a.ts · 第 1–200 行");
    expect(presentTool(call("file_read", { path: "a.ts", offset: 301 })).target).toBe("a.ts · 第 301–500 行");
    expect(presentTool(call("file_read", { path: "a.ts", limit: 50 })).target).toBe("a.ts · 第 1–50 行");
    expect(presentTool(call("file_read", { path: "a.ts", offset: 11, limit: 5000 })).target).toBe(
      "a.ts · 第 11–1010 行",
    );
    expect(presentTool(call("file_read", { path: "a.ts", offset: 11, limit: 5000 })).runningLabel).toBe(
      "正在读取 a.ts",
    );
  });

  it("file_write：写入 + path", () => {
    expect(inline(call("file_write", { path: "out/a.txt", content: "x" }))).toEqual({
      icon: FilePen,
      action: "写入",
      target: "out/a.txt",
      runningLabel: "正在写入 out/a.txt",
    });
  });

  it("file_edit：编辑 + path，replace_all 为 true 时追加“全部替换”", () => {
    const args = { path: "src/lib.rs", old_string: "a", new_string: "b" };
    expect(inline(call("file_edit", args))).toEqual({
      icon: FilePen,
      action: "编辑",
      target: "src/lib.rs",
      runningLabel: "正在编辑 src/lib.rs",
    });
    expect(presentTool(call("file_edit", { ...args, replace_all: true })).target).toBe("src/lib.rs · 全部替换");
    expect(presentTool(call("file_edit", { ...args, replace_all: false })).target).toBe("src/lib.rs");
  });

  it("file_list：列出 + path，\".\" 显示为工作区根目录", () => {
    expect(inline(call("file_list", { path: "." }))).toEqual({
      icon: FolderOpen,
      action: "列出",
      target: "工作区根目录",
      runningLabel: "正在列出 工作区根目录",
    });
    expect(inline(call("file_list", { path: "crates", max_depth: 2 }))).toMatchObject({
      target: "crates",
      runningLabel: "正在列出 crates",
    });
  });

  it("terminal_exec：运行 + 命令第一行，多行追加省略号，有 cwd 时追加 · cwd", () => {
    expect(inline(call("terminal_exec", { command: "cargo test" }))).toEqual({
      icon: Terminal,
      action: "运行",
      target: "cargo test",
      runningLabel: "正在运行 cargo test",
    });
    expect(inline(call("terminal_exec", { command: "cd web\nbun run build", cwd: "packages" }))).toEqual({
      icon: Terminal,
      action: "运行",
      target: "cd web … · packages",
      runningLabel: "正在运行 cd web",
    });
  });

  it("入参缺失、被整体脱敏或字段类型错误时动作不变、目标为空，不抛异常", () => {
    const cases: [string, unknown, string][] = [
      ["file_read", "[REDACTED]", "读取"],
      ["file_read", { path: 42, offset: 3 }, "读取"],
      ["file_write", null, "写入"],
      ["file_edit", { replace_all: true }, "编辑"],
      ["file_list", [], "列出"],
      ["terminal_exec", { command: 42, cwd: "x" }, "运行"],
      ["terminal_exec", undefined, "运行"],
    ];
    for (const [name, args, action] of cases) {
      const presentation = presentTool(call(name, args));
      expect(presentation.action).toBe(action);
      expect(presentation.target).toBe("");
      expect(() => renderDetail(call(name, args, { output: "x" })).unmount()).not.toThrow();
    }
    expect(presentTool(call("file_read", "[REDACTED]")).runningLabel).toBe("正在读取");
    // 可选字段类型错误或非法边界（0、负数、小数）只丢弃派生部分，path 仍然显示。
    expect(presentTool(call("file_read", { path: "a.ts", offset: "3", limit: -1 })).target).toBe("a.ts");
    expect(presentTool(call("file_read", { path: "a.ts", offset: 0 })).target).toBe("a.ts");
    expect(presentTool(call("file_read", { path: "a.ts", limit: 0 })).target).toBe("a.ts");
    expect(presentTool(call("file_read", { path: "a.ts", offset: 1.5, limit: 2.5 })).target).toBe("a.ts");
  });

  it("未知工具兜底：Wrench 图标、原始工具名、现有目标规则与“正在执行”格式，名字带 read 也不当文件工具", () => {
    expect(inline(call("run_cmd", { cmd: "env", api_key: "[REDACTED]" }))).toEqual({
      icon: Wrench,
      action: "run_cmd",
      target: "env",
      runningLabel: "正在执行 run_cmd env",
    });
    expect(inline(call("read_file", { path: "README.md" }))).toEqual({
      icon: Wrench,
      action: "read_file",
      target: "README.md",
      runningLabel: "正在执行 read_file README.md",
    });
    expect(inline(call("plugin_noop", {}))).toEqual({
      icon: Wrench,
      action: "plugin_noop",
      target: "",
      runningLabel: "正在执行 plugin_noop",
    });
  });
});

describe("parseTerminalOutput", () => {
  it("exit_code: 0 且无输出", () => {
    expect(parseTerminalOutput("exit_code: 0")).toEqual({ status: { kind: "exit", code: 0 } });
  });

  it("exit_code 非 0（含 Windows 负数退出码）", () => {
    expect(parseTerminalOutput("exit_code: 101")).toEqual({ status: { kind: "exit", code: 101 } });
    expect(parseTerminalOutput("exit_code: -1073741819")).toEqual({
      status: { kind: "exit", code: -1073741819 },
    });
  });

  it("terminated_by_signal", () => {
    expect(parseTerminalOutput("terminated_by_signal: 9")).toEqual({ status: { kind: "signal", signal: 9 } });
  });

  it("exit_code: unknown", () => {
    expect(parseTerminalOutput("exit_code: unknown")).toEqual({ status: { kind: "unknown" } });
  });

  it("timeout 状态头，附带已收集的输出", () => {
    expect(parseTerminalOutput("timeout: 命令执行超时（超过 30000 ms），已终止进程树\nstdout:\npartial")).toEqual({
      status: { kind: "timeout", ms: 30000 },
      stdout: "partial",
    });
  });

  it("只有 stdout", () => {
    expect(parseTerminalOutput("exit_code: 0\nstdout:\nhello stdout\n")).toEqual({
      status: { kind: "exit", code: 0 },
      stdout: "hello stdout",
    });
  });

  it("只有 stderr", () => {
    expect(parseTerminalOutput("exit_code: 1\nstderr:\nwarn stderr\n")).toEqual({
      status: { kind: "exit", code: 1 },
      stderr: "warn stderr",
    });
  });

  it("stdout 与 stderr 都有：stdout 末尾有无换行都能切开", () => {
    expect(parseTerminalOutput("exit_code: 0\nstdout:\nhello stdout\nstderr:\nwarn stderr\n")).toEqual({
      status: { kind: "exit", code: 0 },
      stdout: "hello stdout",
      stderr: "warn stderr",
    });
    expect(parseTerminalOutput("exit_code: 2\nstdout:\na\nb\nstderr:\nc")).toEqual({
      status: { kind: "exit", code: 2 },
      stdout: "a\nb",
      stderr: "c",
    });
  });

  it("末尾截断提示单独返回", () => {
    expect(parseTerminalOutput("exit_code: 0\nstdout:\nshort head\n[输出已截断：丢弃了 999999 字节]")).toEqual({
      status: { kind: "exit", code: 0 },
      stdout: "short head",
      truncatedNotice: "[输出已截断：丢弃了 999999 字节]",
    });
  });

  it("格式不符返回 null", () => {
    expect(parseTerminalOutput("")).toBeNull();
    expect(parseTerminalOutput("命令被策略拒绝")).toBeNull();
    expect(parseTerminalOutput("exit_code: 0\nunexpected")).toBeNull();
    expect(parseTerminalOutput("exit_code: 0\nstd")).toBeNull();
    expect(parseTerminalOutput("exit_code: abc")).toBeNull();
    expect(parseTerminalOutput("running: terminal_id=term_1")).toBeNull();
  });
});

describe("presentTool 展开区（详情）", () => {
  it("内置工具首行显示原始工具名；file_read 直接显示带行号出参，不重复入参 JSON", () => {
    renderDetail(call("file_read", { path: "a.ts" }, { output: "1| import x\n2| run()" }));
    expect(screen.getByText("file_read")).toBeInTheDocument();
    const detail = screen.getByRole("region", { name: "详情" });
    expect(detail).toHaveTextContent("1| import x 2| run()");
    expect(detail).not.toHaveTextContent('"path"');
  });

  it("file_read 输出为空显示“空文件”，运行中显示“执行中”", () => {
    const { unmount } = renderDetail(call("file_read", { path: "a.ts" }, { output: "" }));
    expect(screen.getByRole("region", { name: "详情" })).toHaveTextContent("空文件");
    unmount();
    renderDetail(call("file_read", { path: "a.ts" }, { status: "running" }));
    expect(screen.getByRole("region", { name: "详情" })).toHaveTextContent("执行中");
  });

  it("file_write 先显示出参一行，再预览 content 前 40 行并提示剩余行数", () => {
    const content = Array.from({ length: 45 }, (_, i) => `line-${i + 1}`).join("\n");
    renderDetail(call("file_write", { path: "a.txt", content }, { output: "已写入 300 字节到 a.txt" }));
    const detail = screen.getByRole("region", { name: "详情" });
    expect(detail.textContent?.indexOf("已写入 300 字节到 a.txt")).toBeLessThan(
      detail.textContent?.indexOf("line-1") ?? -1,
    );
    expect(detail).toHaveTextContent("line-40");
    expect(detail).not.toHaveTextContent("line-41");
    expect(detail).toHaveTextContent("… 另有 5 行");
  });

  it("file_write 带结尾换行符时剥离末尾空行：恰好 40 行不提示剩余，45 行仍计 5 行", () => {
    const exact40 = `${Array.from({ length: 40 }, (_, i) => `line-${i + 1}`).join("\n")}\n`;
    const { unmount } = renderDetail(call("file_write", { path: "a.txt", content: exact40 }, { output: "已写入" }));
    const first = screen.getByRole("region", { name: "详情" });
    expect(first).toHaveTextContent("line-40");
    expect(first).not.toHaveTextContent("另有");
    unmount();

    const with45 = `${Array.from({ length: 45 }, (_, i) => `line-${i + 1}`).join("\n")}\n`;
    renderDetail(call("file_write", { path: "a.txt", content: with45 }, { output: "已写入" }));
    const second = screen.getByRole("region", { name: "详情" });
    expect(second).toHaveTextContent("line-40");
    expect(second).not.toHaveTextContent("line-41");
    expect(second).toHaveTextContent("… 另有 5 行");
  });

  it("file_write 运行中出参位置显示“执行中”，仍显示入参预览", () => {
    renderDetail(call("file_write", { path: "a.txt", content: "hello\n" }, { status: "running" }));
    const detail = screen.getByRole("region", { name: "详情" });
    expect(detail).toHaveTextContent("执行中");
    expect(detail).toHaveTextContent("hello");
    expect(detail).not.toHaveTextContent("另有");
  });

  it("file_edit 按行差异：- 删除行 text-danger/bg-danger-soft、+ 新增行 text-success/bg-success-soft、上下文两空格，之后显示出参", () => {
    renderDetail(
      call(
        "file_edit",
        { path: "a.rs", old_string: "fn a() {\n  old();\n}", new_string: "fn a() {\n  new();\n}" },
        { output: "已在 a.rs 中替换 1 处匹配（共 20 字节）" },
      ),
    );
    const lines = Array.from(document.querySelectorAll("[data-diff-line]"));
    expect(lines.map((line) => line.textContent)).toEqual(["  fn a() {", "-   old();", "+   new();", "  }"]);
    expect(lines.map((line) => (line as HTMLElement).dataset.diffLine)).toEqual(["same", "del", "add", "same"]);
    const detail = screen.getByRole("region", { name: "详情" });
    expect(detail.textContent?.indexOf("已在 a.rs 中替换 1 处匹配")).toBeGreaterThan(
      detail.textContent?.indexOf("new();") ?? Infinity,
    );
  });

  it("file_edit 任一侧超过 400 行时不算差异，改为原文与新文两段", () => {
    const big = Array.from({ length: 401 }, (_, i) => `l${i}`).join("\n");
    renderDetail(call("file_edit", { path: "a.rs", old_string: big, new_string: "short" }, { status: "running" }));
    expect(document.querySelector("[data-diff-line]")).toBeNull();
    expect(screen.getByText("原文")).toBeInTheDocument();
    expect(screen.getByText("新文")).toBeInTheDocument();
    const detail = screen.getByRole("region", { name: "详情" });
    const text = detail.textContent ?? "";
    expect(text).toContain("l0");
    expect(text).toContain("l400");
    expect(text).toContain("short");
    expect(text.indexOf("原文")).toBeLessThan(text.indexOf("l0"));
    expect(text.indexOf("l400")).toBeLessThan(text.indexOf("新文"));
    expect(text.indexOf("新文")).toBeLessThan(text.indexOf("short"));
    expect(detail).toHaveTextContent("执行中");
  });

  it("file_list 直接显示出参", () => {
    renderDetail(call("file_list", { path: "." }, { output: "src/\nsrc/main.tsx\nlink [symlink]" }));
    const detail = screen.getByRole("region", { name: "详情" });
    expect(detail).toHaveTextContent("src/ src/main.tsx link [symlink]");
    expect(detail).not.toHaveTextContent('"path"');
  });

  it("terminal_exec：按平台呈现原生提示符（Windows PS 完整路径 / POSIX 目录 $）、命令高亮、复制按钮与异常状态收口", async () => {
    const execCall = call(
      "terminal_exec",
      { command: "cargo test\n--all", cwd: "crates" },
      {
        output: "exit_code: 1\nstdout:\nrunning 3 tests\nstderr:\nerror: 1 failed\n[输出已截断：丢弃了 12 字节]",
        isError: true,
      },
    );
    expect(presentTool(execCall, { workspaceRoot: "/Users/demo/zach-agent", platform: "macos" }).detailSurface).toBe(
      "terminal",
    );
    const { container, unmount } = renderDetail(execCall, "/Users/demo/zach-agent", "macos");

    const command = screen.getByText((_, node) => node?.tagName === "CODE" && node.textContent === "cargo test\n--all");
    expect(command).toBeInTheDocument();
    expect(container.querySelector("[data-inline-terminal-prompt]")?.textContent).toBe("crates $");
    expect(container.querySelector('[data-cmd-token="cmdlet"]')?.textContent).toBe("cargo");
    // 退出码由 ToolRow 触发行单处呈现，内嵌终端视口内不再重复印状态行。
    expect(screen.queryByText("退出码 1")).not.toBeInTheDocument();
    expect(screen.queryByText("terminal_exec")).not.toBeInTheDocument();
    expect(screen.queryByText("stdout")).not.toBeInTheDocument();
    expect(screen.queryByText("stderr")).not.toBeInTheDocument();
    expect(screen.getByText("[输出已截断：丢弃了 12 字节]")).toBeInTheDocument();
    const text = screen.getByRole("region", { name: "详情" }).textContent ?? "";
    expect(text.indexOf("running 3 tests")).toBeLessThan(text.indexOf("error: 1 failed"));
    expect(text.indexOf("[输出已截断：丢弃了 12 字节]")).toBeGreaterThan(text.indexOf("error: 1 failed"));

    // 复制快捷按钮复制原始命令并切至已复制反馈态
    const writeText = vi.fn().mockResolvedValue(undefined);
    Object.defineProperty(navigator, "clipboard", {
      value: { writeText },
      configurable: true,
    });
    const copyBtn = screen.getByRole("button", { name: "复制命令" });
    fireEvent.click(copyBtn);
    await vi.waitFor(() => {
      expect(writeText).toHaveBeenCalledWith("cargo test\n--all");
      expect(screen.getByRole("button", { name: "已复制命令" })).toBeInTheDocument();
    });
    unmount();

    // Windows 路径自动呈 PowerShell 原生提示符 `PS <完整路径>>`
    const winRendered = renderDetail(
      call("terminal_exec", { command: "Get-ChildItem -File", cwd: "crates/core" }, { output: "exit_code: 0" }),
      "C:\\Users\\demo\\zach-agent",
      "windows",
    );
    expect(winRendered.container.querySelector("[data-inline-terminal-prompt]")?.textContent).toBe(
      "PS C:\\Users\\demo\\zach-agent\\crates\\core>",
    );
    expect(winRendered.container.querySelector('[data-cmd-token="cmdlet"]')?.textContent).toBe("Get-ChildItem");
    expect(winRendered.container.querySelector('[data-cmd-token="flag"]')?.textContent).toBe("-File");
    winRendered.unmount();
  });

  it("terminal_exec 成功终态静默收尾，超时与信号仅经 errorNote 交由触发行单处呈现而不在终端视口重复", () => {
    const okCall = call("terminal_exec", { command: "ls" }, { output: "exit_code: 0\nstdout:\na\n" });
    const { unmount } = renderDetail(okCall);
    expect(screen.queryByText("退出码 0")).not.toBeInTheDocument();
    expect(presentTool(okCall).errorNote).toBeUndefined();
    unmount();

    const timeoutCall = call(
      "terminal_exec",
      { command: "sleep 99" },
      { output: "timeout: 命令执行超时（超过 30000 ms），已终止进程树", isError: true },
    );
    const timeout = renderDetail(timeoutCall);
    expect(screen.queryByText("超时（30.0s）已终止")).not.toBeInTheDocument();
    expect(presentTool(timeoutCall).errorNote).toBe("超时（30.0s）已终止");
    timeout.unmount();

    const signalCall = call("terminal_exec", { command: "yes" }, { output: "terminated_by_signal: 9", isError: true });
    renderDetail(signalCall);
    expect(screen.queryByText("被信号 9 终止")).not.toBeInTheDocument();
    expect(presentTool(signalCall).errorNote).toBe("被信号 9 终止");
  });

  it("terminal_exec 被用户中止（cancelled）时不在终端视口重复状态文案且不产出报错说明", () => {
    const cancelled = call("terminal_exec", { command: "sleep 60" }, { output: "exit_code: 1", status: "cancelled" });
    renderDetail(cancelled);
    expect(screen.queryByText("退出码 1")).not.toBeInTheDocument();
    expect(screen.queryByText("已中止")).not.toBeInTheDocument();
    expect(presentTool(cancelled).errorNote).toBeUndefined();
  });

  it("terminal_exec 解析失败时输出区回退为原文；运行中首字节未到呈呼吸光标而非冗余文案", () => {
    const { unmount } = renderDetail(
      call("terminal_exec", { command: "rm -rf /" }, { output: "命令被策略拒绝：危险命令", isError: true }),
    );
    expect(screen.getByRole("region", { name: "详情" })).toHaveTextContent("命令被策略拒绝：危险命令");
    unmount();
    const { container } = renderDetail(
      call("terminal_exec", { command: "cargo build" }, { status: "running" }),
      "/Users/demo/zach-agent",
      "macos",
    );
    const detail = screen.getByRole("region", { name: "详情" });
    expect(container.querySelector("[data-inline-terminal-prompt]")?.textContent).toBe("zach-agent $");
    expect(detail).toHaveTextContent("cargo build");
    expect(container.querySelector("[data-inline-terminal-cursor]")).toBeInTheDocument();
    expect(detail).not.toHaveTextContent("退出码");
    expect(detail).not.toHaveTextContent("执行中");
  });

  it("terminal_exec 报错说明行取解析出的状态，解析失败时不提供（由调用方回退出参首行）", () => {
    const failed = (output: string) =>
      presentTool(call("terminal_exec", { command: "x" }, { output, isError: true })).errorNote;
    expect(failed("exit_code: 1\nstderr:\nboom")).toBe("退出码 1");
    expect(failed("timeout: 命令执行超时（超过 30000 ms），已终止进程树")).toBe("超时（30.0s）已终止");
    expect(failed("terminated_by_signal: 9")).toBe("被信号 9 终止");
    expect(failed("工作目录不存在")).toBeUndefined();
    expect(presentTool(call("run_cmd", { cmd: "x" }, { output: "exit_code: 1", isError: true })).errorNote).toBeUndefined();
  });

  it("未知工具保持“入参 JSON + 出参文本”两段，不加工具名首行", () => {
    renderDetail(call("run_cmd", { cmd: "env", api_key: "[REDACTED]" }, { output: "TOKEN=[REDACTED]", isError: true }));
    const detail = screen.getByRole("region", { name: "详情" });
    // 块级段落相邻，textContent 中无分隔空白；与改造前 ToolRow 的结构逐字一致。
    expect(detail).toHaveTextContent('入参{ "cmd": "env", "api_key": "[REDACTED]" }出参TOKEN=[REDACTED]');
    expect(screen.queryByText("run_cmd")).not.toBeInTheDocument();
  });

  it("T-094 内嵌终端优先消费 displayText 渲染安全 ANSI 色彩与实时 \\r 折叠，并收口为 3 项终端工具", () => {
    // 1. 终态/历史重载优先使用 output.displayText 渲染彩色 span 且绝不裸露 \x1b 转义字符
    const coloredCall = call(
      "terminal_exec",
      { command: "cargo test -p terminal-pty" },
      {
        output: "exit_code: 0\nstdout:\ntest result: ok. 26 passed",
        displayText: "\x1b[1;32mtest result: ok.\x1b[0m 26 passed",
      },
    );
    const { container, unmount } = renderDetail(coloredCall, "C:\\Users\\demo\\zach-agent");
    expect(container.textContent).not.toContain("\x1b");
    expect(container.textContent).toContain("test result: ok. 26 passed");
    const styled = container.querySelector("[data-ansi-styled]");
    expect(styled).not.toBeNull();
    expect(styled?.textContent).toBe("test result: ok.");
    expect(screen.queryByRole("button", { name: /终端/ })).not.toBeInTheDocument();
    unmount();

    // 2. 运行期 liveOutput 折叠 \r 进度并渲染 ANSI 色彩
    const liveCall: TimelineToolCall = {
      ...call("terminal_exec", { command: "bun run build" }, { status: "running" }),
      liveOutput: { text: "Building 30%\r\x1b[32mBuilt in 1.2s\x1b[0m", truncated: false },
    };
    const liveRendered = renderDetail(liveCall, "/Users/demo/zach-agent");
    expect(liveRendered.container.textContent).toContain("Built in 1.2s");
    expect(liveRendered.container.textContent).not.toContain("Building 30%");
    expect(liveRendered.container.querySelector("[data-ansi-styled]")?.textContent).toBe("Built in 1.2s");
    liveRendered.unmount();

    // 3. 3 项受控终端工具语义展示，已移除旧工具名回落通用展示
    expect(inline(call("terminal_list", {}))).toMatchObject({ icon: Terminal, action: "查看终端", target: "" });
    expect(inline(call("terminal_read", { terminal_id: "term_1" }))).toMatchObject({
      icon: Terminal,
      action: "读取终端",
      target: "term_1",
    });
    expect(inline(call("terminal_read_user", { terminal_id: "term_u1" }))).toMatchObject({
      icon: Wrench,
      action: "terminal_read_user",
    });
    expect(inline(call("terminal_interrupt", { terminal_id: "term_1" }))).toMatchObject({
      icon: Wrench,
      action: "terminal_interrupt",
    });
  });

  it("InlineTerminalDetail 命令区独立固定于输出滚动视口之外，输出区运行期同步贴底且无输出时省略空视口", () => {
    const { rerender, container } = render(
      <InlineTerminalDetail
        command="cargo test"
        promptText="PS C:\demo>"
        running
        liveOutput={{ text: "line 1\n", truncated: false }}
      />,
    );
    const commandBar = container.querySelector("[data-inline-terminal-command]") as HTMLDivElement;
    const viewport = container.querySelector("[data-inline-terminal-viewport]") as HTMLDivElement;
    expect(commandBar).not.toBeNull();
    expect(viewport).not.toBeNull();
    expect(viewport.contains(commandBar)).toBe(false);
    expect(commandBar.contains(viewport)).toBe(false);
    let scrollHeight = 200;
    Object.defineProperty(viewport, "scrollHeight", { get: () => scrollHeight, configurable: true });
    Object.defineProperty(viewport, "clientHeight", { get: () => 80, configurable: true });

    scrollHeight = 260;
    rerender(
      <InlineTerminalDetail
        command="cargo test"
        promptText="PS C:\demo>"
        running
        liveOutput={{ text: "line 1\nline 2\n", truncated: false }}
      />,
    );
    expect(viewport.scrollTop).toBe(260);

    viewport.scrollTop = 20;
    fireEvent.scroll(viewport);
    scrollHeight = 320;
    rerender(
      <InlineTerminalDetail
        command="cargo test"
        promptText="PS C:\demo>"
        running
        liveOutput={{ text: "line 1\nline 2\nline 3\n", truncated: false }}
      />,
    );
    expect(viewport.scrollTop).toBe(20);

    viewport.scrollTop = 230;
    fireEvent.scroll(viewport);
    scrollHeight = 400;
    rerender(
      <InlineTerminalDetail
        command="cargo test"
        promptText="PS C:\demo>"
        running
        liveOutput={{ text: "line 1\nline 2\nline 3\nline 4\n", truncated: false }}
      />,
    );
    expect(viewport.scrollTop).toBe(400);

    // 静默成功退出且无输出时仅保留固定命令栏，不渲染空输出滚动视口
    rerender(<InlineTerminalDetail command="touch a.txt" promptText="$" />);
    expect(container.querySelector("[data-inline-terminal-command]")).not.toBeNull();
    expect(container.querySelector("[data-inline-terminal-viewport]")).toBeNull();
  });

  it("TerminalLiveOutput 使用 useLayoutEffect 同步贴底，用户上翻后暂停自动滚底，滚回底部恢复（T-092）", () => {
    const { rerender, container } = render(
      <TerminalLiveOutput liveOutput={{ text: "line 1\n", truncated: false }} running />,
    );
    const pre = container.querySelector("pre[data-live-output]") as HTMLPreElement;
    expect(pre).not.toBeNull();
    let scrollHeight = 200;
    Object.defineProperty(pre, "scrollHeight", { get: () => scrollHeight, configurable: true });
    Object.defineProperty(pre, "clientHeight", { get: () => 80, configurable: true });

    // 初始增量自动贴底
    scrollHeight = 260;
    rerender(<TerminalLiveOutput liveOutput={{ text: "line 1\nline 2\n", truncated: false }} running />);
    expect(pre.scrollTop).toBe(260);

    // 用户上翻远离底部（距底 260 - 20 - 80 = 160 > 24）后，新增量不再抢滚
    pre.scrollTop = 20;
    fireEvent.scroll(pre);
    scrollHeight = 320;
    rerender(
      <TerminalLiveOutput liveOutput={{ text: "line 1\nline 2\nline 3\n", truncated: false }} running />,
    );
    expect(pre.scrollTop).toBe(20);

    // 用户滚回底部附近（距底 320 - 230 - 80 = 10 <= 24）后，新增量恢复自动贴底
    pre.scrollTop = 230;
    fireEvent.scroll(pre);
    scrollHeight = 400;
    rerender(
      <TerminalLiveOutput liveOutput={{ text: "line 1\nline 2\nline 3\nline 4\n", truncated: false }} running />,
    );
    expect(pre.scrollTop).toBe(400);
  });
});
