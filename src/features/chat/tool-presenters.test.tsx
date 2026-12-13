import { fireEvent, render, screen, within } from "@testing-library/react";
import { afterEach, describe, expect, it, vi } from "vitest";

import type { Platform } from "@/types/ipc-common";
import type { ToolOutputDto } from "@/types/ipc-chat";
import type { TerminalShellSyntax } from "@/types/ipc-terminal";
import type { TimelineToolCall } from "@/types/ui-chat";

import { AttachmentUiContext, type AttachmentUiContextValue } from "./attachments/use-composer-attachments";
import { DetailOpenProvider } from "./timeline/detail-open-context";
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
    status?: TimelineToolCall["status"];
    liveOutput?: TimelineToolCall["liveOutput"];
  } = {},
): TimelineToolCall {
  const status = extra.status ?? (extra.isError ? "error" : "completed");
  const hasOutput = extra.output !== undefined || extra.content !== undefined || extra.displayText !== undefined;
  const content: ToolOutputDto["content"] =
    extra.content ?? (extra.output !== undefined ? [{ type: "text", text: extra.output }] : []);
  return {
    toolUseId: `tu-${toolName}`,
    toolName,
    arguments: args,
    ...(hasOutput
      ? {
          output: {
            content,
            ...(extra.displayText !== undefined ? { displayText: extra.displayText } : {}),
            isError: extra.isError ?? false,
          },
        }
      : {}),
    ...(extra.liveOutput !== undefined ? { liveOutput: extra.liveOutput } : {}),
    status,
  };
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

describe("presentTool 行内映射与兜底", () => {
  it("7 个内置工具与未知工具正确映射 action/target/runningLabel，入参类型异常不抛错", () => {
    const cases: Array<[TimelineToolCall, { action: string; target: string; runningLabel: string }]> = [
      [call("read", { path: "a.ts", offset: 11, limit: 5000 }), { action: "读取", target: "a.ts · 第 11–2010 行", runningLabel: "正在读取 a.ts" }],
      [call("write", { path: "out/a.txt", content: "x" }), { action: "写入", target: "out/a.txt", runningLabel: "正在写入 out/a.txt" }],
      [call("edit", { path: "src/lib.rs", edits: [{ old: "a", new: "b", all: true }] }), { action: "编辑", target: "src/lib.rs · 全部替换", runningLabel: "正在编辑 src/lib.rs" }],
      [call("grep", { pattern: "fn main", path: "crates", glob: "*.rs" }), { action: "搜索", target: "/fn main/ · crates · *.rs", runningLabel: "正在搜索 fn main" }],
      [call("find", { path: "." }), { action: "列出", target: "工作区根目录", runningLabel: "正在列出 工作区根目录" }],
      [call("find", { pattern: "**/*.ts" }), { action: "查找", target: "**/*.ts", runningLabel: "正在查找 **/*.ts" }],
      [call("exec", { command: "cd web\nbun run build", cwd: "packages" }), { action: "运行", target: "cd web … · packages", runningLabel: "正在运行 cd web" }],
      [call("terminals", { id: "t1" }), { action: "读取终端", target: "t1", runningLabel: "正在读取终端 t1" }],
      [call("terminals", {}), { action: "查看终端", target: "", runningLabel: "正在查看终端" }],
      [call("read_plugin", { path: "a.ts" }), { action: "read_plugin", target: "a.ts", runningLabel: "正在执行 read_plugin a.ts" }],
    ];
    for (const [toolCall, expected] of cases) {
      const { action, target, runningLabel } = presentTool(toolCall);
      expect({ action, target, runningLabel }).toEqual(expected);
    }

    for (const [name, args] of [["read", null], ["read", "[REDACTED]"], ["exec", 42]] as const) {
      expect(() => renderDetail(call(name, args, { output: "x" })).unmount()).not.toThrow();
    }
    expect(presentTool(call("read", "[REDACTED]")).runningLabel).toBe("正在读取");
  });
});

describe("presentTool 展开区（组件渲染、交互与安全边界）", () => {
  it("read：移除冗余工具名，展示行号、纯净复制与空/运行中态", async () => {
    const { unmount } = renderDetail(call("read", { path: "a.ts" }, { output: "1| import x\n2| run()" }));
    expect(screen.queryByText("read")).not.toBeInTheDocument();
    const detail = screen.getByRole("region", { name: "详情" });
    expect(detail).toHaveTextContent("a.ts");
    expect(detail).toHaveTextContent("第 1–2 行");
    expect(within(detail).getByText("1")).toBeInTheDocument();
    expect(within(detail).getByText("2")).toBeInTheDocument();

    const writeText = vi.fn().mockResolvedValue(undefined);
    Object.defineProperty(navigator, "clipboard", { value: { writeText }, configurable: true });
    fireEvent.click(screen.getByRole("button", { name: "复制代码" }));
    await vi.waitFor(() => {
      expect(writeText).toHaveBeenCalledWith("import x\nrun()");
    });
    unmount();

    const empty = renderDetail(call("read", { path: "a.ts" }, { output: "" }));
    expect(screen.getByRole("region", { name: "详情" })).toHaveTextContent("空文件");
    empty.unmount();

    renderDetail(call("read", { path: "a.ts" }, { status: "running" }));
    expect(screen.getByRole("region", { name: "详情" })).toHaveTextContent("执行中");
  });

  it("read 图片：支持 LocalFile、Attachment 加载/重试/缺失态，并拒绝 SVG", () => {
    const { unmount: unmountLocal } = renderDetail(
      call("read", { path: "assets/arch.png" }, {
        content: [
          { type: "text", text: "[image assets/arch.png 800x600 2048B]" },
          { type: "image_ref", imageRef: { kind: "local_file", displayPath: "assets/arch.png", mediaType: "image/png", width: 800, height: 600, byteSize: 2048 } },
        ],
      }),
    );
    const localRegion = screen.getByRole("region", { name: "详情" });
    expect(localRegion).toHaveTextContent("image/png · 800 × 600 · 2 KB");
    expect(localRegion).toHaveTextContent("工作区本地原图");
    expect(screen.queryByRole("img")).toBeNull();
    unmountLocal();

    const ensureAttachmentData = vi.fn();
    const mkCtx = (status: "loading" | "active" | "missing" | "error", dataUrl: string | null): AttachmentUiContextValue => ({
      attachmentsBySeqNo: new Map(),
      knownSeqNos: new Set(),
      hoveredSeqNo: null,
      setHoveredSeqNo: () => undefined,
      openLightbox: () => undefined,
      ensureAttachmentData,
      getCachedDataUrl: () => ({ status, dataUrl }),
    });
    const attCall = () =>
      call("read", { path: "shot.png" }, {
        content: [{ type: "image_ref", imageRef: { kind: "attachment", attachmentId: "tool-att-1", mediaType: "image/png", width: 640, height: 480, byteSize: 4096, sourceLabel: "browser:shot" } }],
      });

    const { rerender, unmount: unmountAtt } = render(
      <AttachmentUiContext.Provider value={mkCtx("active", "data:image/png;base64,QUJD")}>
        <section aria-label="详情">{presentTool(attCall()).detail}</section>
      </AttachmentUiContext.Provider>,
    );
    expect(ensureAttachmentData).toHaveBeenCalledWith({ id: "tool-att-1" });
    expect((screen.getByRole("img", { name: "shot.png" }) as HTMLImageElement).src).toBe("data:image/png;base64,QUJD");

    rerender(
      <AttachmentUiContext.Provider value={mkCtx("missing", null)}>
        <section aria-label="详情">{presentTool(attCall()).detail}</section>
      </AttachmentUiContext.Provider>,
    );
    expect(screen.getByRole("region", { name: "详情" })).toHaveTextContent("本地图片已清理或缺失");
    expect(screen.queryByRole("img")).toBeNull();

    rerender(
      <AttachmentUiContext.Provider value={mkCtx("error", null)}>
        <section aria-label="详情">{presentTool(attCall()).detail}</section>
      </AttachmentUiContext.Provider>,
    );
    expect(screen.getByRole("region", { name: "详情" })).toHaveTextContent("本地图片加载失败");
    fireEvent.click(screen.getByRole("button", { name: "重试" }));
    expect(ensureAttachmentData).toHaveBeenCalledTimes(2);
    unmountAtt();

    ensureAttachmentData.mockClear();
    const lazyTree = (open: boolean) => (
      <AttachmentUiContext.Provider value={mkCtx("loading", null)}>
        <DetailOpenProvider value={open}>
          <section aria-label="详情">{presentTool(attCall()).detail}</section>
        </DetailOpenProvider>
      </AttachmentUiContext.Provider>
    );
    const { rerender: rerenderLazy, unmount: unmountLazy } = render(lazyTree(false));
    expect(ensureAttachmentData).not.toHaveBeenCalled();
    rerenderLazy(lazyTree(true));
    expect(ensureAttachmentData).toHaveBeenCalledWith({ id: "tool-att-1" });
    unmountLazy();

    // 非安全光栅类型（如 SVG 脚本载体）绝不作为 img 渲染
    renderDetail(
      call("read", { path: "xss.svg" }, {
        content: [
          { type: "text", text: "[image xss.svg 10B]" },
          { type: "image_ref", imageRef: { kind: "attachment", attachmentId: "tool-att-svg", mediaType: "image/svg+xml", width: 100, height: 100, byteSize: 10 } },
        ],
      }),
    );
    expect(screen.queryByRole("img")).toBeNull();
  });

  it("write：先展示出参再预览前 40 行（剥离末尾换行），支持结构化 diff 与运行中占位", () => {
    const lines = Array.from({ length: 45 }, (_, i) => `line-${i + 1}`);
    const u1 = renderDetail(call("write", { path: "a.txt", content: lines.slice(0, 40).join("\n") + "\n" }, { output: "ok-40" }));
    const r1 = screen.getByRole("region", { name: "详情" });
    expect(r1.textContent?.indexOf("ok-40")).toBeLessThan(r1.textContent?.indexOf("line-1") ?? -1);
    expect(r1).toHaveTextContent("line-40");
    expect(r1).not.toHaveTextContent("另有");
    u1.unmount();

    const u2 = renderDetail(call("write", { path: "a.txt", content: lines.join("\n") }, { output: "ok-45" }));
    const r2 = screen.getByRole("region", { name: "详情" });
    expect(r2).not.toHaveTextContent("line-41");
    expect(r2).toHaveTextContent("… 另有 5 行");
    u2.unmount();

    const diffPayload = JSON.stringify({
      type: "diff",
      hunks: [{ oldStart: 1, newStart: 1, lines: [{ kind: "del", text: "old line" }, { kind: "add", text: "new line" }] }],
    });
    const u3 = renderDetail(call("write", { path: "a.txt", content: "new line" }, { output: "wrote 8B", displayText: diffPayload }));
    expect(screen.getByRole("region", { name: "详情" })).toHaveTextContent("- old line");
    expect(screen.getByRole("region", { name: "详情" })).toHaveTextContent("+ new line");
    u3.unmount();

    renderDetail(call("write", { path: "a.txt", content: "hello\n" }, { status: "running" }));
    expect(screen.getByRole("region", { name: "详情" })).toHaveTextContent("执行中");
    expect(screen.getByRole("region", { name: "详情" })).toHaveTextContent("hello");
  });

  it("edit：支持单双栏手动切换与出参落底；>400 行回退原文/新文对照且无 diff 切换按钮", () => {
    const u1 = renderDetail(
      call("edit", { path: "a.rs", edits: [{ old: "fn a() {\n  old();\n}", new: "fn a() {\n  new();\n}" }] }, { output: "edited a.rs" }),
    );
    fireEvent.click(screen.getByRole("button", { name: "切换单双栏对比" }));
    expect(screen.getByRole("button", { name: "切换为双栏对比" })).toBeInTheDocument();
    fireEvent.click(screen.getByRole("button", { name: "切换为双栏对比" }));
    expect(screen.getByRole("button", { name: "切换为单栏对比" })).toBeInTheDocument();
    expect(screen.getByRole("region", { name: "详情" })).toHaveTextContent("edited a.rs");
    u1.unmount();

    const big = Array.from({ length: 405 }, (_, i) => `l${i + 1}`).join("\n");
    renderDetail(call("edit", { path: "a.rs", edits: [{ old: big, new: "short" }] }, { status: "running" }));
    const bigDetail = screen.getByRole("region", { name: "详情" });
    expect(screen.queryByRole("button", { name: /切换.*对比/ })).toBeNull();
    expect(bigDetail).toHaveTextContent("a.rs");
    expect(bigDetail).toHaveTextContent("原文");
    expect(bigDetail).toHaveTextContent("l400");
    expect(bigDetail).toHaveTextContent("新文");
  });

  it("grep / find / terminals / 未知工具按各自结构化语义渲染", () => {
    const g1 = renderDetail(call("grep", { pattern: "alpha", path: "src" }, { output: "src/a.ts:10:const alpha = 1;\nsrc/b.ts:3:alpha();" }));
    expect(screen.queryByText("grep")).not.toBeInTheDocument();
    expect(screen.getByRole("region", { name: "详情" })).toHaveTextContent("src/a.ts");
    g1.unmount();

    const t1 = renderDetail(call("terminals", { id: "term_1" }, { output: "id=term_1 state=idle cwd=/repo\n---\n[truncated: 128B omitted]\nline out" }));
    expect(screen.queryByText("terminals")).not.toBeInTheDocument();
    expect(screen.getByRole("region", { name: "详情" }).querySelector("pre")?.textContent).toBe("line out");
    t1.unmount();

    const f1 = renderDetail(call("find", { path: "." }, { output: "src/\n  main.tsx" }));
    expect(screen.getByRole("region", { name: "详情" })).not.toHaveTextContent('"path"');
    f1.unmount();

    renderDetail(call("run_cmd", { cmd: "env", api_key: "[REDACTED]" }, { output: "TOKEN=[REDACTED]", isError: true }));
    expect(screen.getByRole("region", { name: "详情" })).toHaveTextContent('"api_key": "[REDACTED]"');
    expect(screen.getByRole("region", { name: "详情" })).toHaveTextContent("TOKEN=[REDACTED]");
  });

  it("exec：提示符与命令复制、超时/中止不重复、ANSI 剥离及命令区/输出视口隔离", async () => {
    const u1 = renderDetail(
      call("exec", { command: "cargo test\n--all" }, { output: "exit 0\ntest ok\n" }),
      "/Users/demo/zach-agent",
      "macos",
    );
    const detail = screen.getByRole("region", { name: "详情" });
    expect(detail).toHaveTextContent("➜ zach-agent");
    expect(detail.querySelector("code")?.textContent).toBe("cargo test\n--all");
    expect(detail).not.toHaveTextContent("退出码 0");

    const writeText = vi.fn().mockResolvedValue(undefined);
    Object.defineProperty(navigator, "clipboard", { value: { writeText }, configurable: true });
    fireEvent.click(screen.getByRole("button", { name: "复制命令" }));
    await vi.waitFor(() => {
      expect(writeText).toHaveBeenCalledWith("cargo test\n--all");
      expect(screen.getByRole("button", { name: "已复制命令" })).toBeInTheDocument();
    });
    u1.unmount();

    const timeoutCall = call("exec", { command: "sleep 60" }, { output: "timeout 30000ms\nstill waiting\n", isError: true });
    const u2 = renderDetail(timeoutCall);
    expect(screen.queryByText("超时（30.0s）已终止")).not.toBeInTheDocument();
    expect(presentTool(timeoutCall).errorNote).toBe("超时（30.0s）已终止");
    u2.unmount();

    const ansiLive = renderDetail(
      call("exec", { command: "vite build" }, { status: "running", liveOutput: { text: "Building 30%\r\x1b[32mBuilt in 1.2s\x1b[0m", truncated: false } }),
    );
    expect(ansiLive.container.textContent).not.toContain("\x1b");
    expect(ansiLive.container.textContent).not.toContain("Building 30%");
    expect(ansiLive.container.textContent).toContain("Built in 1.2s");
    ansiLive.unmount();

    const withOut = render(<InlineTerminalDetail command="ls -la" stdout="file1\nfile2" promptDir="zach-agent" />);
    const code = withOut.container.querySelector("code") as HTMLElement;
    const viewport = withOut.container.querySelector("pre")?.parentElement as HTMLElement;
    expect(viewport.contains(code)).toBe(false);
    withOut.unmount();

    const noOut = render(<InlineTerminalDetail command="mkdir tmp" promptDir="zach-agent" />);
    expect(noOut.container.querySelector("pre")).toBeNull();
  });

  it("TerminalLiveOutput 与 InlineTerminalDetail 遵守 24px 阈值贴底，用户上翻暂停后滚回恢复", () => {
    const assertStick = (el: HTMLElement, rerenderLines: (text: string) => void) => {
      let height = 260;
      Object.defineProperty(el, "clientHeight", { configurable: true, get: () => 80 });
      Object.defineProperty(el, "scrollHeight", { configurable: true, get: () => height });
      el.scrollTop = 260;

      height = 320;
      el.scrollTop = 20;
      fireEvent.scroll(el);
      rerenderLines("line 1\nline 2\nline 3\n");
      expect(el.scrollTop).toBe(20);

      el.scrollTop = 230;
      fireEvent.scroll(el);
      height = 400;
      rerenderLines("line 1\nline 2\nline 3\nline 4\n");
      expect(el.scrollTop).toBe(400);
    };

    const live = render(<TerminalLiveOutput liveOutput={{ text: "line 1\n", truncated: false }} running />);
    assertStick(live.container.querySelector("pre") as HTMLPreElement, (text) =>
      live.rerender(<TerminalLiveOutput liveOutput={{ text, truncated: false }} running />),
    );
    live.unmount();

    const detail = render(<InlineTerminalDetail command="cargo test" liveOutput={{ text: "line 1\n", truncated: false }} running />);
    assertStick(detail.container.querySelector("pre")?.parentElement as HTMLDivElement, (text) =>
      detail.rerender(<InlineTerminalDetail command="cargo test" liveOutput={{ text, truncated: false }} running />),
    );
  });
});
