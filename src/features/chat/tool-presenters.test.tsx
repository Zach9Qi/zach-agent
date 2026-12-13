import { fireEvent, render, screen } from "@testing-library/react";
import {
  FilePen,
  FilePlus2,
  FileText,
  FolderOpen,
  List,
  Search,
  Terminal,
  Wrench,
} from "lucide-react";
import { afterEach, describe, expect, it, vi } from "vitest";

import type { Platform } from "@/types/ipc-common";
import type { ToolOutputDto } from "@/types/ipc-chat";
import type { TerminalShellSyntax } from "@/types/ipc-terminal";
import type { TimelineToolCall, TimelineToolCallStatus } from "@/types/ui-chat";

import {
  AttachmentUiContext,
  type AttachmentUiContextValue,
} from "./attachments/use-composer-attachments";
import { parseTerminalOutput } from "./timeline/terminal-output";
import { InlineTerminalDetail, TerminalLiveOutput } from "./timeline/tool-details";
import { presentTool } from "./timeline/tool-presenters";

function call(
  toolName: string,
  args: unknown,
  extra: {
    output?: string;
    content?: ToolOutputDto["content"];
    displayText?: string;
    isError?: boolean;
    status?: TimelineToolCallStatus;
  } = {},
): TimelineToolCall {
  const status = extra.status ?? (extra.isError ? "error" : "completed");
  const hasOutput = extra.output !== undefined || extra.content !== undefined;
  return {
    toolUseId: "tu",
    toolName,
    arguments: args,
    status,
    ...(hasOutput
      ? {
          output: {
            content: extra.content ?? [{ type: "text", text: extra.output ?? "" }],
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
  terminalShellSyntax?: TerminalShellSyntax | null,
) {
  return render(
    <section aria-label="详情">
      {presentTool(toolCall, { workspaceRoot, platform, terminalShellSyntax }).detail}
    </section>,
  );
}

afterEach(() => {
  vi.restoreAllMocks();
});

describe("presentTool 行内（折叠态）", () => {
  it("read：读取 + path；offset/limit 派生 第 A–B 行，缺省取 1 与 2000，limit 超过 2000 按 2000 截取", () => {
    expect(inline(call("read", { path: "src/main.tsx" }))).toEqual({
      icon: FileText,
      action: "读取",
      target: "src/main.tsx",
      runningLabel: "正在读取 src/main.tsx",
    });
    expect(presentTool(call("read", { path: "a.ts", offset: 1, limit: 200 })).target).toBe("a.ts · 第 1–200 行");
    expect(presentTool(call("read", { path: "a.ts", offset: 301 })).target).toBe("a.ts · 第 301–2300 行");
    expect(presentTool(call("read", { path: "a.ts", limit: 50 })).target).toBe("a.ts · 第 1–50 行");
    expect(presentTool(call("read", { path: "a.ts", offset: 11, limit: 5000 })).target).toBe(
      "a.ts · 第 11–2010 行",
    );
    expect(presentTool(call("read", { path: "a.ts", offset: 11, limit: 5000 })).runningLabel).toBe(
      "正在读取 a.ts",
    );
  });

  it("write：写入 + path", () => {
    expect(inline(call("write", { path: "out/a.txt", content: "x" }))).toEqual({
      icon: FilePlus2,
      action: "写入",
      target: "out/a.txt",
      runningLabel: "正在写入 out/a.txt",
    });
  });

  it("edit：编辑 + path，edits[].all 为 true 时追加“全部替换”", () => {
    const args = { path: "src/lib.rs", edits: [{ old: "a", new: "b" }] };
    expect(inline(call("edit", args))).toEqual({
      icon: FilePen,
      action: "编辑",
      target: "src/lib.rs",
      runningLabel: "正在编辑 src/lib.rs",
    });
    expect(
      presentTool(call("edit", { path: "src/lib.rs", edits: [{ old: "a", new: "b", all: true }] })).target,
    ).toBe("src/lib.rs · 全部替换");
    expect(
      presentTool(call("edit", { path: "src/lib.rs", edits: [{ old: "a", new: "b", all: false }] })).target,
    ).toBe("src/lib.rs");
  });

  it("grep 与 find：搜索/列出/查找清晰映射", () => {
    expect(inline(call("grep", { pattern: "fn main", path: "crates", glob: "*.rs" }))).toEqual({
      icon: Search,
      action: "搜索",
      target: "/fn main/ · crates · *.rs",
      runningLabel: "正在搜索 fn main",
    });
    expect(inline(call("find", { path: "." }))).toEqual({
      icon: FolderOpen,
      action: "列出",
      target: "工作区根目录",
      runningLabel: "正在列出 工作区根目录",
    });
    expect(inline(call("find", { path: "crates", depth: 2 }))).toMatchObject({
      target: "crates",
      runningLabel: "正在列出 crates",
    });
    expect(inline(call("find", { pattern: "**/*.ts" }))).toEqual({
      icon: FolderOpen,
      action: "查找",
      target: "**/*.ts",
      runningLabel: "正在查找 **/*.ts",
    });
  });

  it("exec：运行 + 命令第一行，多行追加省略号，有 cwd 时追加 · cwd", () => {
    expect(inline(call("exec", { command: "cargo test" }))).toEqual({
      icon: Terminal,
      action: "运行",
      target: "cargo test",
      runningLabel: "正在运行 cargo test",
    });
    expect(inline(call("exec", { command: "cd web\nbun run build", cwd: "packages" }))).toEqual({
      icon: Terminal,
      action: "运行",
      target: "cd web … · packages",
      runningLabel: "正在运行 cd web",
    });
  });

  it("入参缺失、被整体脱敏或字段类型错误时动作不变、目标为空，不抛异常", () => {
    const cases: [string, unknown, string][] = [
      ["read", "[REDACTED]", "读取"],
      ["read", { path: 42, offset: 3 }, "读取"],
      ["write", null, "写入"],
      ["edit", { edits: [{ old: "a", new: "b", all: true }] }, "编辑"],
      ["grep", [], "搜索"],
      ["find", { pattern: 42 }, "列出"],
      ["exec", { command: 42, cwd: "x" }, "运行"],
      ["exec", undefined, "运行"],
      ["terminals", { id: 123 }, "查看终端"],
    ];
    for (const [name, args, action] of cases) {
      const presentation = presentTool(call(name, args));
      expect(presentation.action).toBe(action);
      expect(presentation.target).toBe("");
      expect(() => renderDetail(call(name, args, { output: "x" })).unmount()).not.toThrow();
    }
    expect(presentTool(call("read", "[REDACTED]")).runningLabel).toBe("正在读取");
    // 可选字段类型错误或非法边界（0、负数、小数）只丢弃派生部分，path 仍然显示。
    expect(presentTool(call("read", { path: "a.ts", offset: "3", limit: -1 })).target).toBe("a.ts");
    expect(presentTool(call("read", { path: "a.ts", offset: 0 })).target).toBe("a.ts");
    expect(presentTool(call("read", { path: "a.ts", limit: 0 })).target).toBe("a.ts");
    expect(presentTool(call("read", { path: "a.ts", offset: 1.5, limit: 2.5 })).target).toBe("a.ts");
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
  it("exit 0 且无输出", () => {
    expect(parseTerminalOutput("exit 0")).toEqual({ status: { kind: "exit", code: 0 } });
  });

  it("exit 非 0（含 Windows 负数退出码）", () => {
    expect(parseTerminalOutput("exit 101")).toEqual({ status: { kind: "exit", code: 101 } });
    expect(parseTerminalOutput("exit -1073741819")).toEqual({
      status: { kind: "exit", code: -1073741819 },
    });
  });

  it("timeout 状态头，附带已收集的输出", () => {
    expect(parseTerminalOutput("timeout 30000ms\npartial")).toEqual({
      status: { kind: "timeout", ms: 30000 },
      stdout: "partial",
    });
  });

  it("普通合并流输出", () => {
    expect(parseTerminalOutput("exit 0\nhello stdout\n")).toEqual({
      status: { kind: "exit", code: 0 },
      stdout: "hello stdout",
    });
  });

  it("中间截断溢写提示单独提取，保留头尾输出并用省略符分隔", () => {
    expect(
      parseTerminalOutput(
        "exit 1\nhead context\n[truncated: 999999B omitted; full log saved to C:\\temp\\exec_1.log (use read with offset/limit)]\ntail error",
      ),
    ).toEqual({
      status: { kind: "exit", code: 1 },
      stdout: "head context\n…\ntail error",
      truncatedNotice:
        "[truncated: 999999B omitted; full log saved to C:\\temp\\exec_1.log (use read with offset/limit)]",
    });
    expect(parseTerminalOutput("exit 0\nshort head\n[truncated: 120B omitted]")).toEqual({
      status: { kind: "exit", code: 0 },
      stdout: "short head",
      truncatedNotice: "[truncated: 120B omitted]",
    });
  });

  it("格式不符返回 null", () => {
    expect(parseTerminalOutput("")).toBeNull();
    expect(parseTerminalOutput("命令被策略拒绝")).toBeNull();
    expect(parseTerminalOutput("exit abc")).toBeNull();
    expect(parseTerminalOutput("running: terminal_id=term_1")).toBeNull();
  });
});

describe("presentTool 展开区（详情）", () => {
  it("移除冗余内部工具名；read 展示高亮代码、对齐行号槽与纯净复制，不重复入参 JSON", async () => {
    renderDetail(call("read", { path: "a.ts" }, { output: "1| import x\n2| run()" }));
    expect(screen.queryByText("read")).not.toBeInTheDocument();
    const detail = screen.getByRole("region", { name: "详情" });
    expect(detail).toHaveTextContent("a.ts");
    expect(detail).toHaveTextContent("第 1–2 行");
    expect(detail.querySelectorAll("[data-code-line-no]")).toHaveLength(2);
    expect(detail.querySelector(".hljs-keyword")).toHaveTextContent("import");
    expect(detail.querySelector(".hljs-title.function_")).toHaveTextContent("run");
    expect(detail).not.toHaveTextContent('"path"');

    const writeText = vi.fn().mockResolvedValue(undefined);
    Object.defineProperty(navigator, "clipboard", { value: { writeText }, configurable: true });
    fireEvent.click(screen.getByRole("button", { name: "复制代码" }));
    await vi.waitFor(() => {
      expect(writeText).toHaveBeenCalledWith("import x\nrun()");
    });
  });

  it("read 图片返回按 LocalFile 元信息卡与 Attachment 懒加载/缺失态渲染，拒绝 SVG", () => {
    const { unmount: unmountLocal } = renderDetail(
      call(
        "read",
        { path: "assets/arch.png" },
        {
          output: "",
          content: [
            { type: "text", text: "[image assets/arch.png 800x600 2048B]" },
            {
              type: "image_ref",
              imageRef: {
                kind: "local_file",
                displayPath: "assets/arch.png",
                mediaType: "image/png",
                width: 800,
                height: 600,
                byteSize: 2048,
              },
            },
          ],
        },
      ),
    );
    const localRegion = screen.getByRole("region", { name: "详情" });
    expect(localRegion).toHaveTextContent("image/png · 800 × 600 · 2 KB");
    expect(localRegion).toHaveTextContent("工作区本地原图");
    expect(screen.queryByRole("img")).toBeNull();
    unmountLocal();

    const makeAttachmentCall = () =>
      call(
        "read",
        { path: "shot.png" },
        {
          output: "",
          content: [
            {
              type: "image_ref",
              imageRef: {
                kind: "attachment",
                attachmentId: "tool-att-1",
                mediaType: "image/png",
                width: 640,
                height: 480,
                byteSize: 4096,
                sourceLabel: "browser:shot",
              },
            },
          ],
        },
      );

    const ensureAttachmentData = vi.fn();
    const mkCtx = (
      status: "loading" | "active" | "missing" | "error",
      dataUrl: string | null,
    ): AttachmentUiContextValue => ({
      attachmentsBySeqNo: new Map(),
      knownSeqNos: new Set(),
      hoveredSeqNo: null,
      setHoveredSeqNo: () => undefined,
      openLightbox: () => undefined,
      ensureAttachmentData,
      getCachedDataUrl: () => ({ status, dataUrl }),
    });

    const { rerender, unmount: unmountAtt } = render(
      <AttachmentUiContext.Provider value={mkCtx("active", "data:image/png;base64,QUJD")}>
        <section aria-label="详情">{presentTool(makeAttachmentCall()).detail}</section>
      </AttachmentUiContext.Provider>,
    );
    expect(ensureAttachmentData).toHaveBeenCalledWith({ id: "tool-att-1" });
    const img = screen.getByRole("img", { name: "shot.png" }) as HTMLImageElement;
    expect(img.src).toBe("data:image/png;base64,QUJD");
    expect(screen.getByRole("region", { name: "详情" })).toHaveTextContent("image/png · 640 × 480 · 4 KB");

    rerender(
      <AttachmentUiContext.Provider value={mkCtx("missing", null)}>
        <section aria-label="详情">{presentTool(makeAttachmentCall()).detail}</section>
      </AttachmentUiContext.Provider>,
    );
    expect(screen.getByRole("region", { name: "详情" })).toHaveTextContent("本地图片已清理或缺失");
    expect(screen.queryByRole("img")).toBeNull();

    rerender(
      <AttachmentUiContext.Provider value={mkCtx("error", null)}>
        <section aria-label="详情">{presentTool(makeAttachmentCall()).detail}</section>
      </AttachmentUiContext.Provider>,
    );
    expect(screen.getByRole("region", { name: "详情" })).toHaveTextContent("本地图片加载失败");
    fireEvent.click(screen.getByRole("button", { name: "重试" }));
    expect(ensureAttachmentData).toHaveBeenCalledTimes(2);
    unmountAtt();

    // 非安全光栅类型（如 SVG 脚本载体）绝不作为 img 渲染
    renderDetail(
      call(
        "read",
        { path: "xss.svg" },
        {
          output: "",
          content: [
            { type: "text", text: "[image xss.svg 10B]" },
            {
              type: "image_ref",
              imageRef: {
                kind: "attachment",
                attachmentId: "tool-att-svg",
                mediaType: "image/svg+xml",
                width: 100,
                height: 100,
                byteSize: 10,
              },
            },
          ],
        },
      ),
    );
    expect(screen.queryByRole("img")).toBeNull();
  });

  it("read 输出为空显示“空文件”，运行中显示“执行中”", () => {
    const { unmount } = renderDetail(call("read", { path: "a.ts" }, { output: "" }));
    expect(screen.getByRole("region", { name: "详情" })).toHaveTextContent("空文件");
    unmount();
    renderDetail(call("read", { path: "a.ts" }, { status: "running" }));
    expect(screen.getByRole("region", { name: "详情" })).toHaveTextContent("执行中");
  });

  it("write 先显示出参一行，再预览 content 前 40 行（覆写带 displayText 结构化 diff 时渲染 diff）", () => {
    const content = Array.from({ length: 45 }, (_, i) => `line-${i + 1}`).join("\n");
    const { unmount } = renderDetail(
      call("write", { path: "a.txt", content }, { output: "wrote 300B to a.txt" }),
    );
    const detail = screen.getByRole("region", { name: "详情" });
    expect(detail.textContent?.indexOf("wrote 300B to a.txt")).toBeLessThan(
      detail.textContent?.indexOf("line-1") ?? -1,
    );
    expect(detail).toHaveTextContent("line-40");
    expect(detail).not.toHaveTextContent("line-41");
    expect(detail).toHaveTextContent("… 另有 5 行");
    unmount();

    const structuredPayload = JSON.stringify({
      hunks: [
        {
          oldStart: 1,
          newStart: 1,
          lines: [
            { kind: "del", text: "old line" },
            { kind: "add", text: "new line" },
          ],
        },
      ],
    });
    renderDetail(
      call("write", { path: "a.txt", content: "new line" }, { output: "wrote 8B to a.txt", displayText: structuredPayload }),
    );
    expect(document.querySelector('[data-diff-line="del"]')).toHaveTextContent("- old line");
    expect(document.querySelector('[data-diff-line="add"]')).toHaveTextContent("+ new line");
  });

  it("write 带结尾换行符时剥离末尾空行：恰好 40 行不提示剩余，45 行仍计 5 行", () => {
    const exact40 = `${Array.from({ length: 40 }, (_, i) => `line-${i + 1}`).join("\n")}\n`;
    const { unmount } = renderDetail(call("write", { path: "a.txt", content: exact40 }, { output: "wrote 40 lines" }));
    const first = screen.getByRole("region", { name: "详情" });
    expect(first).toHaveTextContent("line-40");
    expect(first).not.toHaveTextContent("另有");
    unmount();

    const with45 = `${Array.from({ length: 45 }, (_, i) => `line-${i + 1}`).join("\n")}\n`;
    renderDetail(call("write", { path: "a.txt", content: with45 }, { output: "wrote 45 lines" }));
    const second = screen.getByRole("region", { name: "详情" });
    expect(second).toHaveTextContent("line-40");
    expect(second).not.toHaveTextContent("line-41");
    expect(second).toHaveTextContent("… 另有 5 行");
  });

  it("write 运行中出参位置显示“执行中”，仍显示入参预览", () => {
    renderDetail(call("write", { path: "a.txt", content: "hello\n" }, { status: "running" }));
    const detail = screen.getByRole("region", { name: "详情" });
    expect(detail).toHaveTextContent("执行中");
    expect(detail).toHaveTextContent("hello");
    expect(detail).not.toHaveTextContent("另有");
  });

  it("edit 渲染响应式 Unified / Split 语法高亮差异及行内字符级强调，支持手动切换单双栏与出参落底", () => {
    renderDetail(
      call(
        "edit",
        { path: "a.rs", edits: [{ old: "fn a() {\n  old();\n}", new: "fn a() {\n  new();\n}" }] },
        { output: "edited a.rs (1 edit(s), +1 -1)" },
      ),
    );
    expect(screen.queryByText("edit")).not.toBeInTheDocument();
    const unified = document.querySelector('[data-diff-layout="unified"]') as HTMLElement;
    const split = document.querySelector('[data-diff-layout="split"]') as HTMLElement;
    expect(unified).not.toBeNull();
    expect(split).not.toBeNull();

    const unifiedLines = Array.from(unified.querySelectorAll("[data-diff-line]"));
    expect(unifiedLines.map((line) => line.textContent)).toEqual(["  fn a() {", "-   old();", "+   new();", "  }"]);
    expect(unifiedLines.map((line) => (line as HTMLElement).dataset.diffLine)).toEqual([
      "same",
      "del",
      "add",
      "same",
    ]);
    expect(unified.querySelector(".diff-inline-del")).toHaveTextContent("old");
    expect(unified.querySelector(".diff-inline-add")).toHaveTextContent("new");
    expect(unified.querySelector(".hljs-keyword")).toHaveTextContent("fn");

    const toggle = screen.getByRole("button", { name: "切换单双栏对比" });
    fireEvent.click(toggle);
    expect(document.querySelector('[data-diff-layout="split"]')).toBeNull();
    expect(screen.getByRole("button", { name: "切换为双栏对比" })).toBeInTheDocument();

    fireEvent.click(screen.getByRole("button", { name: "切换为双栏对比" }));
    expect(document.querySelector('[data-diff-layout="unified"]')).toBeNull();
    expect(document.querySelector('[data-diff-layout="split"]')).not.toBeNull();

    const detail = screen.getByRole("region", { name: "详情" });
    expect(detail.textContent?.indexOf("edited a.rs")).toBeGreaterThan(
      detail.textContent?.indexOf("new();") ?? Infinity,
    );
  });

  it("grep 分组展示内容命中、统计、文件列表且去除原始工具名", () => {
    const { unmount } = renderDetail(
      call(
        "grep",
        { pattern: "alpha", path: "src" },
        { output: "src/a.ts:10:const alpha = 1;\nsrc/a.ts-11-const beta = 2;\nsrc/b.ts:3:alpha();" },
      ),
    );
    expect(screen.queryByText("grep")).not.toBeInTheDocument();
    const detail = screen.getByRole("region", { name: "详情" });
    expect(detail).toHaveTextContent("2 个文件 · 2 处匹配");
    expect(detail).toHaveTextContent("L10");
    expect(detail).toHaveTextContent("src/a.ts");
    unmount();

    const { unmount: unmountList } = renderDetail(
      call("terminals", {}, { output: "term_1 | PowerShell | idle | C:\\repo (awaiting_input)" }),
    );
    const listDetail = screen.getByRole("region", { name: "详情" });
    expect(screen.queryByText("terminals")).not.toBeInTheDocument();
    expect(listDetail).toHaveTextContent("term_1");
    expect(listDetail).toHaveTextContent("PowerShell");
    expect(listDetail).toHaveTextContent("awaiting_input");
    unmountList();

    // grep 报错不误识别成文件列表
    const { unmount: unmountGrepErr } = renderDetail(
      call("grep", { pattern: "" }, { output: "parameter `pattern` cannot be empty", isError: true }),
    );
    const grepErrDetail = screen.getByRole("region", { name: "详情" });
    expect(grepErrDetail).toHaveTextContent("parameter `pattern` cannot be empty");
    expect(grepErrDetail).not.toHaveTextContent("个文件");
    unmountGrepErr();

    // terminals 单终端输出剥离 Rust `---` 分隔行并展示截断说明
    const { unmount: unmountTermDetail } = renderDetail(
      call(
        "terminals",
        { id: "term_1" },
        { output: "id=term_1 state=idle cwd=/repo\n---\n[truncated: 128B omitted]\nline out" },
      ),
    );
    const termDetail = screen.getByRole("region", { name: "详情" });
    expect(termDetail).toHaveTextContent("line out");
    expect(termDetail).toHaveTextContent("[truncated: 128B omitted]");
    expect(termDetail.querySelector("pre")?.textContent).toBe("line out");
    unmountTermDetail();
  });

  it("edit 任一侧超过 400 行时保留固定顶栏、滚动限高与原文/新文对照", () => {
    const big = Array.from({ length: 401 }, (_, i) => `l${i}`).join("\n");
    renderDetail(call("edit", { path: "a.rs", edits: [{ old: big, new: "short" }] }, { status: "running" }));
    expect(document.querySelector("[data-diff-line]")).toBeNull();
    expect(document.querySelector("[data-tool-detail-frame]")).not.toBeNull();
    expect(document.querySelector("[data-tool-detail-header]")).toHaveTextContent("a.rs");
    expect(document.querySelector("[data-tool-detail-viewport]")).not.toBeNull();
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

  it("find 直接显示出参", () => {
    renderDetail(call("find", { path: "." }, { output: "src/\n  main.tsx\nlink [symlink]" }));
    const detail = screen.getByRole("region", { name: "详情" });
    expect(detail).toHaveTextContent("src/ main.tsx link [symlink]");
    expect(detail).not.toHaveTextContent('"path"');
  });

  it("exec：全平台统一呈现 zsh 风格短目录提示符、按生效 shell 语法区分高亮与转义、复制按钮与异常状态收口", async () => {
    const execCall = call(
      "exec",
      { command: "cargo test\n--all", cwd: "crates" },
      {
        output:
          "exit 1\nrunning 3 tests\n[truncated: 12B omitted]\nerror: 1 failed",
        isError: true,
      },
    );
    expect(presentTool(execCall, { workspaceRoot: "/Users/demo/zach-agent", platform: "macos" }).detailSurface).toBe(
      "terminal",
    );
    const { container, unmount } = renderDetail(execCall, "/Users/demo/zach-agent", "macos");

    const command = screen.getByText((_, node) => node?.tagName === "CODE" && node.textContent === "cargo test\n--all");
    expect(command).toBeInTheDocument();
    const macPrompt = container.querySelector("[data-inline-terminal-prompt]");
    expect(macPrompt?.textContent).toBe("➜ crates");
    expect(macPrompt?.getAttribute("title")).toBe("/Users/demo/zach-agent/crates");
    expect(macPrompt?.getAttribute("data-prompt-syntax")).toBe("posix");
    expect(container.querySelector("[data-inline-terminal-cmd]")?.getAttribute("data-cmd-syntax")).toBe("posix");
    expect(container.querySelector('[data-cmd-token="cmdlet"]')?.textContent).toBe("cargo");
    // 退出码由 ToolRow 触发行单处呈现，内嵌终端视口内不再重复印状态行。
    expect(screen.queryByText("退出码 1")).not.toBeInTheDocument();
    expect(screen.queryByText("exec")).not.toBeInTheDocument();
    expect(screen.queryByText("stdout")).not.toBeInTheDocument();
    expect(screen.queryByText("stderr")).not.toBeInTheDocument();
    expect(screen.getByText("[truncated: 12B omitted]")).toBeInTheDocument();
    const text = screen.getByRole("region", { name: "详情" }).textContent ?? "";
    expect(text.indexOf("running 3 tests")).toBeLessThan(text.indexOf("error: 1 failed"));
    expect(text.indexOf("[truncated: 12B omitted]")).toBeGreaterThan(text.indexOf("error: 1 failed"));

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

    // Windows PowerShell：统一短目录提示符 `➜ <目录名>`（悬停展示完整 Windows 路径）+ powerShell 语法高亮
    const winRendered = renderDetail(
      call(
        "exec",
        { command: 'Get-ChildItem "C:\\Users\\demo\\" -File', cwd: "crates/core" },
        { output: "exit 0" },
      ),
      "C:\\Users\\demo\\zach-agent",
      "windows",
      "powerShell",
    );
    const winPrompt = winRendered.container.querySelector("[data-inline-terminal-prompt]");
    expect(winPrompt?.textContent).toBe("➜ core");
    expect(winPrompt?.getAttribute("title")).toBe("C:\\Users\\demo\\zach-agent\\crates\\core");
    expect(winPrompt?.getAttribute("data-prompt-syntax")).toBe("powerShell");
    expect(
      winRendered.container.querySelector("[data-inline-terminal-cmd]")?.getAttribute("data-cmd-syntax"),
    ).toBe("powerShell");
    expect(winRendered.container.querySelector('[data-cmd-token="cmdlet"]')?.textContent).toBe("Get-ChildItem");
    expect(winRendered.container.querySelector('[data-cmd-token="string"]')?.textContent).toBe('"C:\\Users\\demo\\"');
    expect(winRendered.container.querySelector('[data-cmd-token="flag"]')?.textContent).toBe("-File");
    winRendered.unmount();

    // Windows Git Bash（platform === "windows" 且 terminalShellSyntax === "posix"）：
    // 不回落 PowerShell 语法，使用 POSIX 提示符色与反斜杠双引号转义规则
    const gitBashRendered = renderDetail(
      call("exec", { command: 'echo "a\\"b" | wc -c' }, { output: "exit 0\n4" }),
      "C:\\Users\\demo\\zach-agent",
      "windows",
      "posix",
    );
    const gitBashPrompt = gitBashRendered.container.querySelector("[data-inline-terminal-prompt]");
    expect(gitBashPrompt?.textContent).toBe("➜ zach-agent");
    expect(gitBashPrompt?.getAttribute("title")).toBe("C:\\Users\\demo\\zach-agent");
    expect(gitBashPrompt?.getAttribute("data-prompt-syntax")).toBe("posix");
    expect(
      gitBashRendered.container.querySelector("[data-inline-terminal-cmd]")?.getAttribute("data-cmd-syntax"),
    ).toBe("posix");
    expect(
      Array.from(gitBashRendered.container.querySelectorAll('[data-cmd-token="cmdlet"]')).map(
        (node) => node.textContent,
      ),
    ).toEqual(["echo", "wc"]);
    expect(gitBashRendered.container.querySelector('[data-cmd-token="string"]')?.textContent).toBe('"a\\"b"');
    gitBashRendered.unmount();

    // 无工作区且无 cwd 时精确回退为纯 `➜`，不带 title 与目录节点
    const bareRendered = renderDetail(
      call("exec", { command: "pwd" }, { output: "exit 0\n/\n" }),
      null,
      "linux",
      "posix",
    );
    const barePrompt = bareRendered.container.querySelector("[data-inline-terminal-prompt]");
    expect(barePrompt?.textContent).toBe("➜");
    expect(barePrompt?.hasAttribute("title")).toBe(false);
    expect(bareRendered.container.querySelector("[data-inline-terminal-prompt-dir]")).toBeNull();
    bareRendered.unmount();
  });

  it("exec 成功终态静默收尾，超时仅经 errorNote 交由触发行单处呈现而不在终端视口重复", () => {
    const okCall = call("exec", { command: "ls" }, { output: "exit 0\na\n" });
    const { unmount } = renderDetail(okCall);
    expect(screen.queryByText("退出码 0")).not.toBeInTheDocument();
    expect(presentTool(okCall).errorNote).toBeUndefined();
    unmount();

    const timeoutCall = call(
      "exec",
      { command: "sleep 99" },
      { output: "timeout 30000ms", isError: true },
    );
    const timeout = renderDetail(timeoutCall);
    expect(screen.queryByText("超时（30.0s）已终止")).not.toBeInTheDocument();
    expect(presentTool(timeoutCall).errorNote).toBe("超时（30.0s）已终止");
    timeout.unmount();
  });

  it("exec 被用户中止（cancelled）时不在终端视口重复状态文案且不产出报错说明", () => {
    const cancelled = call("exec", { command: "sleep 60" }, { output: "exit 1", status: "cancelled" });
    renderDetail(cancelled);
    expect(screen.queryByText("退出码 1")).not.toBeInTheDocument();
    expect(screen.queryByText("已中止")).not.toBeInTheDocument();
    expect(presentTool(cancelled).errorNote).toBeUndefined();
  });

  it("exec 解析失败时输出区回退为原文；运行中首字节未到呈呼吸光标而非冗余文案", () => {
    const { unmount } = renderDetail(
      call("exec", { command: "rm -rf /" }, { output: "命令被策略拒绝：危险命令", isError: true }),
    );
    expect(screen.getByRole("region", { name: "详情" })).toHaveTextContent("命令被策略拒绝：危险命令");
    unmount();
    const { container } = renderDetail(
      call("exec", { command: "cargo build" }, { status: "running" }),
      "/Users/demo/zach-agent",
      "macos",
    );
    const detail = screen.getByRole("region", { name: "详情" });
    expect(container.querySelector("[data-inline-terminal-prompt]")?.textContent).toBe("➜ zach-agent");
    expect(detail).toHaveTextContent("cargo build");
    expect(container.querySelector("[data-inline-terminal-cursor]")).toBeInTheDocument();
    expect(detail).not.toHaveTextContent("退出码");
    expect(detail).not.toHaveTextContent("执行中");
  });

  it("exec 报错说明行取解析出的状态，解析失败时不提供（由调用方回退出参首行）", () => {
    const failed = (output: string) =>
      presentTool(call("exec", { command: "x" }, { output, isError: true })).errorNote;
    expect(failed("exit 1\nboom")).toBe("退出码 1");
    expect(failed("timeout 30000ms")).toBe("超时（30.0s）已终止");
    expect(failed("timeout 120000ms")).toBe("超时（2m 00s）已终止");
    expect(failed("工作目录不存在")).toBeUndefined();
    expect(presentTool(call("run_cmd", { cmd: "x" }, { output: "exit 1", isError: true })).errorNote).toBeUndefined();
  });

  it("未知工具保持“入参 JSON + 出参文本”两段，不加工具名首行", () => {
    renderDetail(call("run_cmd", { cmd: "env", api_key: "[REDACTED]" }, { output: "TOKEN=[REDACTED]", isError: true }));
    const detail = screen.getByRole("region", { name: "详情" });
    // 块级段落相邻，textContent 中无分隔空白；与改造前 ToolRow 的结构逐字一致。
    expect(detail).toHaveTextContent('入参{ "cmd": "env", "api_key": "[REDACTED]" }出参TOKEN=[REDACTED]');
    expect(screen.queryByText("run_cmd")).not.toBeInTheDocument();
  });

  it("T-094 内嵌终端优先消费 displayText 渲染安全 ANSI 色彩与实时 \\r 折叠，并收口 terminals 为单工具双态", () => {
    // 1. 终态/历史重载优先使用 output.displayText 渲染彩色 span 且绝不裸露 \x1b 转义字符
    const coloredCall = call(
      "exec",
      { command: "cargo test -p terminal-pty" },
      {
        output: "exit 0\ntest result: ok. 26 passed",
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
      ...call("exec", { command: "bun run build" }, { status: "running" }),
      liveOutput: { text: "Building 30%\r\x1b[32mBuilt in 1.2s\x1b[0m", truncated: false },
    };
    const liveRendered = renderDetail(liveCall, "/Users/demo/zach-agent");
    expect(liveRendered.container.textContent).toContain("Built in 1.2s");
    expect(liveRendered.container.textContent).not.toContain("Building 30%");
    expect(liveRendered.container.querySelector("[data-ansi-styled]")?.textContent).toBe("Built in 1.2s");
    liveRendered.unmount();

    // 3. terminals 合并列举/读取双态展示，旧 terminal_* 工具名回落通用展示
    expect(inline(call("terminals", {}))).toMatchObject({ icon: List, action: "查看终端", target: "" });
    expect(inline(call("terminals", { id: "term_1" }))).toMatchObject({
      icon: Terminal,
      action: "读取终端",
      target: "term_1",
    });
    expect(inline(call("terminal_list", {}))).toMatchObject({
      icon: Wrench,
      action: "terminal_list",
    });
    expect(inline(call("terminal_read", { terminal_id: "term_1" }))).toMatchObject({
      icon: Wrench,
      action: "terminal_read",
    });
  });

  it("InlineTerminalDetail 命令区独立固定于输出滚动视口之外，输出区运行期同步贴底且无输出时省略空视口", () => {
    const { rerender, container } = render(
      <InlineTerminalDetail
        command="cargo test"
        promptDir="demo"
        commandSyntax="powerShell"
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
        promptDir="demo"
        commandSyntax="powerShell"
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
        promptDir="demo"
        commandSyntax="powerShell"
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
        promptDir="demo"
        commandSyntax="powerShell"
        running
        liveOutput={{ text: "line 1\nline 2\nline 3\nline 4\n", truncated: false }}
      />,
    );
    expect(viewport.scrollTop).toBe(400);

    // 静默成功退出且无输出时仅保留固定命令栏，不渲染空输出滚动视口
    rerender(<InlineTerminalDetail command="touch a.txt" />);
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
