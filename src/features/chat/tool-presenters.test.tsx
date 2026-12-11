import { fireEvent, render, screen } from "@testing-library/react";
import { FilePen, FileText, FolderOpen, Terminal, Wrench } from "lucide-react";
import { describe, expect, it, vi } from "vitest";

import type { TimelineTerminalLink, TimelineToolCall, TimelineToolCallStatus } from "@/types/ui-chat";

import { parseTerminalOutput, terminalStatusLabel } from "./timeline/terminal-output";
import { TerminalLiveOutput } from "./timeline/tool-details";
import { presentTool } from "./timeline/tool-presenters";

function call(
  toolName: string,
  args: unknown,
  extra: { output?: string; isError?: boolean; status?: TimelineToolCallStatus } = {},
): TimelineToolCall {
  const status = extra.status ?? (extra.isError ? "error" : "completed");
  return {
    toolUseId: "tu",
    toolName,
    arguments: args,
    status,
    ...(extra.output !== undefined
      ? { output: { content: [{ type: "text", text: extra.output }], isError: extra.isError ?? false } }
      : {}),
  };
}

function inline(toolCall: TimelineToolCall) {
  const { icon, action, target, runningLabel } = presentTool(toolCall);
  return { icon, action, target, runningLabel };
}

function renderDetail(toolCall: TimelineToolCall) {
  return render(<section aria-label="详情">{presentTool(toolCall).detail}</section>);
}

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
    expect(parseTerminalOutput("running: terminal_id=")).toBeNull();
    expect(parseTerminalOutput("running: terminal_id=term 1")).toBeNull();
  });

  it("running: terminal_id=<id> 解析后台/超时保活状态头、屏幕纯文本与截断提示（T-092）", () => {
    expect(parseTerminalOutput("running: terminal_id=term_1")).toEqual({
      status: { kind: "running", terminalId: "term_1" },
    });
    expect(parseTerminalOutput("running: terminal_id=term_2\nserver ready on :5173\n")).toEqual({
      status: { kind: "running", terminalId: "term_2" },
      stdout: "server ready on :5173",
    });
    expect(
      parseTerminalOutput("running: terminal_id=term_3\nline1\nline2\n[输出已截断：丢弃了 128 字节]"),
    ).toEqual({
      status: { kind: "running", terminalId: "term_3" },
      stdout: "line1\nline2",
      truncatedNotice: "[输出已截断：丢弃了 128 字节]",
    });
    expect(terminalStatusLabel({ kind: "running", terminalId: "term_1" })).toBe("正在终端中运行");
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

  it("terminal_exec：$ 命令区、退出码状态行、stdout/stderr 小标题与末尾截断提示按序呈现", () => {
    renderDetail(
      call(
        "terminal_exec",
        { command: "cargo test\n--all", cwd: "crates" },
        {
          output: "exit_code: 1\nstdout:\nrunning 3 tests\nstderr:\nerror: 1 failed\n[输出已截断：丢弃了 12 字节]",
          isError: true,
        },
      ),
    );
    const command = screen.getByText((_, node) => node?.tagName === "PRE" && node.textContent === "$ cargo test\n--all");
    expect(command).toBeInTheDocument();
    expect(screen.getByText("退出码 1")).toBeInTheDocument();
    expect(screen.getByText("stdout")).toBeInTheDocument();
    expect(screen.getByText("running 3 tests")).toBeInTheDocument();
    expect(screen.getByText("stderr")).toBeInTheDocument();
    expect(screen.getByText("error: 1 failed")).toBeInTheDocument();
    expect(screen.getByText("[输出已截断：丢弃了 12 字节]")).toBeInTheDocument();
    const text = screen.getByRole("region", { name: "详情" }).textContent ?? "";
    expect(text.indexOf("running 3 tests")).toBeLessThan(text.indexOf("error: 1 failed"));
    expect(text.trimEnd().endsWith("[输出已截断：丢弃了 12 字节]")).toBe(true);
  });

  it("terminal_exec 成功、超时与信号的状态行文案及 errorNote 区分正常与异常终态", () => {
    const okCall = call("terminal_exec", { command: "ls" }, { output: "exit_code: 0\nstdout:\na\n" });
    const { unmount } = renderDetail(okCall);
    expect(screen.getByText("退出码 0")).toBeInTheDocument();
    expect(presentTool(okCall).errorNote).toBeUndefined();
    unmount();

    const timeoutCall = call(
      "terminal_exec",
      { command: "sleep 99" },
      { output: "timeout: 命令执行超时（超过 30000 ms），已终止进程树", isError: true },
    );
    const timeout = renderDetail(timeoutCall);
    expect(screen.getByText("超时（30.0s）已终止")).toBeInTheDocument();
    expect(presentTool(timeoutCall).errorNote).toBe("超时（30.0s）已终止");
    timeout.unmount();

    const signalCall = call("terminal_exec", { command: "yes" }, { output: "terminated_by_signal: 9", isError: true });
    renderDetail(signalCall);
    expect(screen.getByText("被信号 9 终止")).toBeInTheDocument();
    expect(presentTool(signalCall).errorNote).toBe("被信号 9 终止");
  });

  it("terminal_exec 被用户中止（cancelled）时保留状态行文案且不产出报错说明", () => {
    const cancelled = call("terminal_exec", { command: "sleep 60" }, { output: "exit_code: 1", status: "cancelled" });
    renderDetail(cancelled);
    expect(screen.getByText("退出码 1")).toBeInTheDocument();
    expect(presentTool(cancelled).errorNote).toBeUndefined();
  });

  it("terminal_exec 解析失败时输出区回退为原文；运行中只显示命令与“执行中”", () => {
    const { unmount } = renderDetail(
      call("terminal_exec", { command: "rm -rf /" }, { output: "命令被策略拒绝：危险命令", isError: true }),
    );
    expect(screen.getByRole("region", { name: "详情" })).toHaveTextContent("命令被策略拒绝：危险命令");
    unmount();
    renderDetail(call("terminal_exec", { command: "cargo build" }, { status: "running" }));
    const detail = screen.getByRole("region", { name: "详情" });
    expect(detail).toHaveTextContent("$ cargo build");
    expect(detail).toHaveTextContent("执行中");
    expect(detail).not.toHaveTextContent("退出码");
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

  it("T-092 终端工具联动：running 头中性展示、展开区「在终端中查看」、awaitingInput 互斥提示与 4 项新增终端工具", () => {
    const onOpenTerminal = vi.fn();
    const terminalsById = new Map([
      ["term_live", { terminalId: "term_live", role: "agent" as const, running: true, awaitingInput: false }],
      ["term_wait", { terminalId: "term_wait", role: "agent" as const, running: true, awaitingInput: true }],
    ]);
    const link: TimelineTerminalLink = { terminalsById, onOpenTerminal };

    // 1. 前台运行中由 tool_terminal_bound 绑定：展开区显示「在终端中查看」，点击回调聚焦目标终端
    const fgCall: TimelineToolCall = {
      ...call("terminal_exec", { command: "bun run dev" }, { status: "running" }),
      terminalId: "term_live",
    };
    const fgPres = presentTool(fgCall, link);
    expect(fgPres.terminalBanner).toBeUndefined();
    const { unmount: unmountFg } = render(<section aria-label="详情">{fgPres.detail}</section>);
    fireEvent.click(screen.getByRole("button", { name: "在终端中查看" }));
    expect(onOpenTerminal).toHaveBeenCalledWith("term_live");
    unmountFg();

    // 2. 后台保活输出 running: terminal_id=term_live：非报错中性展示并产出 running_background 横幅，展开区不重复按钮
    const bgCall = call(
      "terminal_exec",
      { command: "bun run dev", background: true },
      { output: "running: terminal_id=term_live\nlistening on :5173" },
    );
    const bgPres = presentTool(bgCall, link);
    expect(bgPres.errorNote).toBeUndefined();
    expect(bgPres.terminalBanner).toEqual({ kind: "running_background", terminalId: "term_live" });
    const { unmount: unmountBg } = render(<section aria-label="详情">{bgPres.detail}</section>);
    expect(screen.getByText("正在终端中运行")).toBeInTheDocument();
    expect(screen.getByText("listening on :5173")).toBeInTheDocument();
    expect(screen.queryByRole("button", { name: "在终端中查看" })).not.toBeInTheDocument();
    unmountBg();

    // 3. awaitingInput 优先产出 awaiting_input 轻提示横幅，展开区不重复按钮
    const waitCall: TimelineToolCall = {
      ...call("terminal_exec", { command: "rm -i foo" }, { status: "running" }),
      terminalId: "term_wait",
    };
    const waitPres = presentTool(waitCall, link);
    expect(waitPres.terminalBanner).toEqual({ kind: "awaiting_input", terminalId: "term_wait" });
    const { unmount: unmountWait } = render(<section aria-label="详情">{waitPres.detail}</section>);
    expect(screen.queryByRole("button", { name: /终端/ })).not.toBeInTheDocument();
    unmountWait();

    // 3b. 多步复用同一持久 PTY 时，历史已完成/失败/中止的前台命令绝不误报等待输入横幅，仅留中性「在终端中查看」
    for (const finishedReuse of [
      {
        ...call("terminal_exec", { command: "git status" }, { output: "exit_code: 0\nstdout:\nok" }),
        terminalId: "term_wait",
      },
      {
        ...call("terminal_exec", { command: "false" }, { output: "exit_code: 1", isError: true }),
        terminalId: "term_wait",
      },
      {
        ...call("terminal_exec", { command: "sleep 30" }, { status: "cancelled" }),
        terminalId: "term_wait",
      },
    ]) {
      const reusedPres = presentTool(finishedReuse, link);
      expect(reusedPres.terminalBanner).toBeUndefined();
      const { unmount } = render(<section aria-label="详情">{reusedPres.detail}</section>);
      expect(screen.getByRole("button", { name: "在终端中查看" })).toBeInTheDocument();
      expect(screen.queryByRole("button", { name: "接管终端" })).not.toBeInTheDocument();
      unmount();
    }

    // 4. 目标终端已关闭（不在 terminalsById）：零死按钮与零横幅
    const closedCall: TimelineToolCall = {
      ...call("terminal_exec", { command: "echo done" }, { output: "exit_code: 0" }),
      terminalId: "term_gone",
    };
    const closedPres = presentTool(closedCall, link);
    expect(closedPres.terminalBanner).toBeUndefined();
    const { unmount: unmountClosed } = render(<section aria-label="详情">{closedPres.detail}</section>);
    expect(screen.queryByRole("button", { name: /终端/ })).not.toBeInTheDocument();
    unmountClosed();

    // 5. T-091 新增 4 项内置终端工具语义展示
    expect(inline(call("terminal_list", {}))).toMatchObject({ icon: Terminal, action: "查看终端", target: "" });
    expect(inline(call("terminal_read", { terminal_id: "term_live" }))).toMatchObject({
      icon: Terminal,
      action: "读取终端",
      target: "term_live",
    });
    expect(inline(call("terminal_read_user", { terminal_id: "term_u1" }))).toMatchObject({
      icon: Terminal,
      action: "读取用户终端",
      target: "term_u1",
    });
    expect(inline(call("terminal_interrupt", { terminal_id: "term_live", force: true }))).toMatchObject({
      icon: Terminal,
      action: "强制终止终端",
      target: "term_live",
    });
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
