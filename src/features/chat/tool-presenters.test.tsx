import { fireEvent, render, screen, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { afterEach, describe, expect, it, vi } from "vitest";

import type { Platform } from "@/types/ipc-common";
import type { ToolOutputDto } from "@/types/ipc-chat";
import type { TerminalShellSyntax } from "@/types/ipc-terminal";
import type { TimelineToolCall } from "@/types/ui-chat";

import { AttachmentProvider } from "./attachments/AttachmentViews";
import { InlineTerminalDetail, TerminalLiveOutput } from "./timeline/tool-details";
import { presentTool } from "./timeline/tool-presenters";

interface TauriConvertWindow extends Window {
  isTauri?: boolean;
  __TAURI_INTERNALS__?: {
    convertFileSrc?: (filePath: string, protocol?: string) => string;
    invoke?: (cmd: string, args?: Record<string, unknown>) => Promise<unknown>;
  };
}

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
  const win = window as TauriConvertWindow;
  delete win.isTauri;
  delete win.__TAURI_INTERNALS__;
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

  it("read 图片：经 attachmentUrl 懒加载原图，支持缺失/错误降级，点击共用灯箱并拒绝 SVG 与零尺寸", async () => {
    const user = userEvent.setup({ delay: null });
    const validSha = "a".repeat(64);
    const makeImageCall = (
      path: string,
      imageRef: { sha256: string; mediaType: string; width: number; height: number; byteSize: number },
    ) =>
      call("read", { path }, {
        content: [
          { type: "text", text: `[image ${path} ${imageRef.width}x${imageRef.height} ${imageRef.byteSize}B]` },
          { type: "image_ref", imageRef },
        ],
      });

    // 非桌面环境时 attachmentUrl 返回 null -> 直接降级「图片不可用」
    const nonDesktop = renderDetail(
      makeImageCall("shot.png", { sha256: validSha, mediaType: "image/png", width: 640, height: 480, byteSize: 4096 }),
    );
    expect(screen.getByRole("region", { name: "详情" })).toHaveTextContent("shot.png");
    expect(screen.getByRole("region", { name: "详情" })).toHaveTextContent("图片不可用");
    expect(screen.queryByRole("img")).toBeNull();
    nonDesktop.unmount();

    // 桌面桥接就绪时直接以 lazy loading <img src={attachmentUrl} /> 渲染，并在 onError 后切为「图片不可用」
    const invoke = vi.fn<(cmd: string, args?: Record<string, unknown>) => Promise<unknown>>(async (cmd) =>
      cmd === "save_image" ? { saved: true } : undefined,
    );
    const win = window as TauriConvertWindow;
    win.isTauri = true;
    win.__TAURI_INTERNALS__ = {
      convertFileSrc: (filePath: string, protocol?: string) => `http://${protocol}.localhost/${filePath}`,
      invoke: (cmd, args) => invoke(cmd, args),
    };
    const desktop = render(
      <AttachmentProvider sessionId="sess-tool">
        <section aria-label="详情">
          {
            presentTool(
              makeImageCall("shot.png", {
                sha256: validSha,
                mediaType: "image/png",
                width: 640,
                height: 480,
                byteSize: 4096,
              }),
              { platform: "windows" },
            ).detail
          }
        </section>
      </AttachmentProvider>,
    );
    const region = screen.getByRole("region", { name: "详情" });
    expect(region).toHaveTextContent("shot.png");
    expect(region).not.toHaveTextContent("640 × 480");
    expect(region).not.toHaveTextContent("工作区本地原图");
    const img = screen.getByRole("img", { name: "shot.png" }) as HTMLImageElement;
    expect(img.src).toBe(`http://attachment.localhost/${validSha}.png`);
    expect(img).toHaveAttribute("loading", "lazy");

    // 点击工具读图卡片通过 AttachmentProvider 共用灯箱打开大图，顶栏复制/下载携带路径与 blob_ref
    await user.click(screen.getByRole("button", { name: "查看shot.png" }));
    const dialog = await screen.findByRole("dialog");
    expect(within(dialog).getByRole("heading", { name: "shot.png" })).toBeInTheDocument();
    expect(within(dialog).getByRole("img", { name: "shot.png" })).toHaveAttribute(
      "src",
      `http://attachment.localhost/${validSha}.png`,
    );
    await user.click(within(dialog).getByRole("button", { name: "复制图片" }));
    expect(invoke).toHaveBeenCalledWith("copy_image", {
      input: { source: { kind: "blob_ref", sha256: validSha } },
    });
    await user.click(within(dialog).getByRole("button", { name: "下载图片" }));
    expect(invoke).toHaveBeenCalledWith("save_image", {
      input: { source: { kind: "blob_ref", sha256: validSha }, suggestedName: "shot.png" },
    });
    await user.click(within(dialog).getByRole("button", { name: "关闭对话框" }));
    expect(screen.queryByRole("dialog")).toBeNull();

    fireEvent.error(img);
    expect(screen.getByRole("region", { name: "详情" })).toHaveTextContent("图片不可用");
    expect(screen.queryByRole("img")).toBeNull();
    desktop.unmount();

    // 非法 sha256 即使在桌面环境也返回 null -> 降级「图片不可用」
    const badHash = renderDetail(
      makeImageCall("bad-hash.png", { sha256: "not-a-sha", mediaType: "image/png", width: 100, height: 100, byteSize: 10 }),
    );
    expect(screen.getByRole("region", { name: "详情" })).toHaveTextContent("图片不可用");
    expect(screen.queryByRole("img")).toBeNull();
    badHash.unmount();

    // 非安全光栅类型（如 SVG 脚本载体）与零尺寸绝不作为 img 渲染
    const svgView = renderDetail(
      makeImageCall("xss.svg", { sha256: validSha, mediaType: "image/svg+xml", width: 100, height: 100, byteSize: 10 }),
    );
    expect(screen.queryByRole("img")).toBeNull();
    svgView.unmount();

    const zeroDim = renderDetail(
      makeImageCall("zero.png", { sha256: validSha, mediaType: "image/png", width: 0, height: 100, byteSize: 10 }),
    );
    expect(screen.queryByRole("img")).toBeNull();
    zeroDim.unmount();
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
