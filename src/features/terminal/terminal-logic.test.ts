import { Terminal } from "@xterm/xterm";
import { afterEach, describe, expect, it, vi } from "vitest";

import STYLES_SOURCE from "@/styles.css?raw";
import type { TerminalSessionDto } from "@/types/ipc-terminal";

import {
  installTerminalQueryBlocker,
  isRightPaneToggleKey,
  sanitizeTerminalUserInput,
  splitTerminalInputChunks,
} from "./terminal-input-filter";
import {
  normalizeXtermColor,
  readTerminalThemeFromCss,
  subscribeTerminalThemeChanges,
} from "./terminal-theme";
import {
  applyTerminalRegistryEvent,
  estimateInitialTerminalSize,
  formatTerminalFooterPath,
  formatTerminalTabTitle,
  hasActiveTerminalActivity,
  resolveActiveTerminalId,
  selectVisibleTerminals,
  shellShortLabel,
} from "./terminal-view-model";

function makeSession(overrides: Partial<TerminalSessionDto> = {}): TerminalSessionDto {
  return {
    terminalId: "term-1",
    role: "user",
    shellKind: "zsh",
    cwd: "/Users/demo/project",
    cwdTrust: "verified",
    cols: 80,
    rows: 24,
    commandState: { kind: "idle" },
    alternateScreen: false,
    awaitingInput: false,
    ...overrides,
  };
}

describe("terminal-input-filter：禁止自动查询应答回注与 UTF-8 安全分片", () => {
  it("剥离 DSR/CPR、DA1/DA2/DA3、DECRPM 与 OSC 颜色应答，保留用户输入与控制键", () => {
    expect(sanitizeTerminalUserInput("\x1b[12;34R")).toBe("");
    expect(sanitizeTerminalUserInput("\x1b[0n")).toBe("");
    expect(sanitizeTerminalUserInput("\x1b[?1;2c")).toBe("");
    expect(sanitizeTerminalUserInput("\x1b[>0;276;0c")).toBe("");
    expect(sanitizeTerminalUserInput("\x1b[?2004;2$y")).toBe("");
    expect(sanitizeTerminalUserInput("\x1b]11;rgb:1212/1515/1c1c\x07")).toBe("");
    expect(sanitizeTerminalUserInput("\x1b]10;rgb:e6e6/eaea/f2f2\x1b\\")).toBe("");

    // 真实用户输入、中文、控制键、方向键与括号粘贴必须完整透传
    expect(sanitizeTerminalUserInput("echo 你好\r")).toBe("echo 你好\r");
    expect(sanitizeTerminalUserInput("\x03")).toBe("\x03");
    expect(sanitizeTerminalUserInput("\x1b")).toBe("\x1b");
    expect(sanitizeTerminalUserInput("\x1b[A\x1b[B\x1b[C\x1b[D")).toBe("\x1b[A\x1b[B\x1b[C\x1b[D");
    expect(sanitizeTerminalUserInput("\x1b[200~hello\x1b[201~")).toBe("\x1b[200~hello\x1b[201~");
    expect(sanitizeTerminalUserInput("ls\x1b[1;1R -la\r")).toBe("ls -la\r");
  });

  it("xterm parser 拦截 CSI 6 n / CSI c / CSI > c / OSC 11 ? 后不向 onData 产生任何自动应答", async () => {
    const term = new Terminal({ cols: 80, rows: 24 });
    const disposables = installTerminalQueryBlocker(term.parser);
    const emitted: string[] = [];
    const dataSub = term.onData((chunk) => emitted.push(chunk));

    await new Promise<void>((resolve) => {
      term.write("\x1b[6n\x1b[5n\x1b[c\x1b[>c\x1b[?2004$p\x1b]11;?\x07hello", () => resolve());
    });

    expect(emitted).toEqual([]);
    dataSub.dispose();
    for (const d of disposables) d.dispose();
    term.dispose();
  });

  it("按 UTF-8 字节上限安全切分长文本，不劈裂多字节中文字符", () => {
    const chinese = "中".repeat(10); // 每字符 3 字节，共 30 字节
    const chunks = splitTerminalInputChunks(chinese, 10);
    expect(chunks.join("")).toBe(chinese);
    const encoder = new TextEncoder();
    for (const chunk of chunks) {
      expect(encoder.encode(chunk).length).toBeLessThanOrEqual(10);
    }
    expect(splitTerminalInputChunks("")).toEqual([]);
  });

  it("按平台精确判定 Ctrl/Cmd + J 右栏快捷键并排除 IME 合成态", () => {
    const base = { key: "j", ctrlKey: false, metaKey: false, altKey: false, shiftKey: false, isComposing: false };
    expect(isRightPaneToggleKey({ ...base, ctrlKey: true }, "windows")).toBe(true);
    expect(isRightPaneToggleKey({ ...base, metaKey: true }, "windows")).toBe(false);
    expect(isRightPaneToggleKey({ ...base, metaKey: true }, "macos")).toBe(true);
    expect(isRightPaneToggleKey({ ...base, ctrlKey: true }, "macos")).toBe(false);
    expect(isRightPaneToggleKey({ ...base, ctrlKey: true, isComposing: true }, "windows")).toBe(false);
    expect(isRightPaneToggleKey({ ...base, ctrlKey: true, shiftKey: true }, "windows")).toBe(false);
  });
});

describe("terminal-view-model：注册表归并、会话隔离与活跃呼吸点", () => {
  it("幂等归并 created/updated/exited/closed 增量事件", () => {
    const s1 = makeSession({ terminalId: "t-1", cwd: "/repo/a" });
    const afterCreate = applyTerminalRegistryEvent([], { kind: "created", session: s1 });
    expect(afterCreate).toHaveLength(1);
    const dedupCreate = applyTerminalRegistryEvent(afterCreate, { kind: "created", session: s1 });
    expect(dedupCreate).toHaveLength(1);

    const updated = makeSession({
      terminalId: "t-1",
      cwd: "/repo/b",
      commandState: { kind: "running", commandId: "c1", startedAtMs: 10 },
      awaitingInput: true,
    });
    const afterUpdate = applyTerminalRegistryEvent(dedupCreate, { kind: "updated", session: updated });
    expect(afterUpdate[0]?.cwd).toBe("/repo/b");
    expect(hasActiveTerminalActivity(afterUpdate)).toBe(true);

    const afterExit = applyTerminalRegistryEvent(afterUpdate, {
      kind: "exited",
      terminalId: "t-1",
      exitCode: 130,
    });
    expect(afterExit[0]?.commandState).toEqual({ kind: "exited", exitCode: 130 });
    expect(afterExit[0]?.awaitingInput).toBe(false);
    expect(hasActiveTerminalActivity(afterExit)).toBe(false);

    const afterClose = applyTerminalRegistryEvent(afterExit, { kind: "closed", terminalId: "t-1" });
    expect(afterClose).toEqual([]);
  });

  it("按会话隔离 Agent 终端，同时保留全局与当前会话 User 终端", () => {
    const all = [
      makeSession({ terminalId: "u-global", role: "user" }),
      makeSession({ terminalId: "u-s1", role: "user", sessionId: "s-1" }),
      makeSession({ terminalId: "a-s1", role: "agent", sessionId: "s-1" }),
      makeSession({ terminalId: "u-s2", role: "user", sessionId: "s-2" }),
      makeSession({ terminalId: "a-s2", role: "agent", sessionId: "s-2" }),
    ];

    expect(selectVisibleTerminals(all, "s-1").map((t) => t.terminalId)).toEqual([
      "u-global",
      "u-s1",
      "a-s1",
    ]);
    expect(selectVisibleTerminals(all, "s-2").map((t) => t.terminalId)).toEqual([
      "u-global",
      "u-s2",
      "a-s2",
    ]);
    expect(selectVisibleTerminals(all, null).map((t) => t.terminalId)).toEqual(["u-global"]);
  });

  it("派生去冗余标签标题、底部路径与活动标签回退", () => {
    expect(shellShortLabel("windowsPowerShell")).toBe("powershell");
    expect(formatTerminalTabTitle(makeSession({ cwd: "C:\\Users\\demo\\zach-agent\\" }))).toBe("zach-agent");
    // cwd 与当前工作区一致时不重复目录名，改用 shell 简名
    expect(
      formatTerminalTabTitle(makeSession({ cwd: "C:\\Users\\demo\\zach-agent\\", shellKind: "pwsh" }), {
        workspaceRoot: "c:/users/demo/zach-agent",
      }),
    ).toBe("pwsh");
    // Agent 终端优先展示当前命令短名
    expect(
      formatTerminalTabTitle(makeSession({ role: "agent", cwd: "/Users/demo/zach-agent", shellKind: "pwsh" }), {
        workspaceRoot: "/Users/demo/zach-agent",
        commandLabel: "bun run dev",
      }),
    ).toBe("bun run dev");
    expect(formatTerminalTabTitle(makeSession({ cwd: "/", shellKind: "zsh" }))).toBe("zsh");
    expect(formatTerminalTabTitle(makeSession({ cwd: "C:\\", shellKind: "pwsh" }))).toBe("pwsh");

    expect(formatTerminalFooterPath("/Users/demo/zach-agent", "/Users/demo/zach-agent")).toBe("zach-agent");
    expect(
      formatTerminalFooterPath("/Users/demo/zach-agent/crates/pty", "/Users/demo/zach-agent"),
    ).toBe("zach-agent/crates/pty");
    expect(formatTerminalFooterPath("/opt/tools/bin/sub", "/Users/demo/zach-agent")).toBe("…/bin/sub");
    expect(formatTerminalFooterPath("")).toBe("—");

    const list = [makeSession({ terminalId: "t-1" }), makeSession({ terminalId: "t-2" })];
    expect(resolveActiveTerminalId(list, "t-2")).toBe("t-2");
    expect(resolveActiveTerminalId(list, "t-missing")).toBe("t-1");
    expect(resolveActiveTerminalId([], "t-1")).toBeNull();
  });

  it("按工作面板视口尺寸估算初始 PTY 行列数（扣减内边距与 26px 底栏），无效尺寸返回 null 且受后端上下限钳位", () => {
    expect(estimateInitialTerminalSize(null)).toBeNull();
    expect(estimateInitialTerminalSize({ width: 0, height: 600 })).toBeNull();
    expect(estimateInitialTerminalSize({ width: 480, height: 0 })).toBeNull();
    expect(estimateInitialTerminalSize({ width: 24, height: 600 })).toBeNull();
    expect(estimateInitialTerminalSize({ width: 480, height: 48 })).toBeNull();
    expect(estimateInitialTerminalSize({ width: Number.NaN, height: 600 })).toBeNull();

    // 480x600: (480 - 14 - 14) / 7.8 = 57 列，(600 - 24 - 26) / 19.5 = 28 行
    expect(estimateInitialTerminalSize({ width: 480, height: 600 })).toEqual({
      cols: 57,
      rows: 28,
    });
    // 窄视口与超大视口按后端 MIN/MAX 钳位
    expect(estimateInitialTerminalSize({ width: 80, height: 80 })).toEqual({
      cols: 20,
      rows: 5,
    });
    expect(estimateInitialTerminalSize({ width: 10_000, height: 10_000 })).toEqual({
      cols: 500,
      rows: 200,
    });
  });
});

describe("terminal-theme：CSS 变量读取、CSS Color 4 归一化与主题实时订阅", () => {
  const injectedVars: string[] = [];

  function extractCssBlock(rawCss: string, header: string): Map<string, string> {
    const stripped = rawCss.replace(/\/\*[\s\S]*?\*\//g, "");
    const escaped = header.replace(/[.*+?^${}()|[\]\\]/g, "\\$&");
    const match = new RegExp(`(?:^|[\\s}])${escaped}\\s*\\{`).exec(stripped);
    if (!match) throw new Error(`未找到 CSS 块 ${header}`);
    const start = match.index + match[0].length;
    let depth = 1;
    let end = start;
    for (let i = start; i < stripped.length; i += 1) {
      if (stripped[i] === "{") depth += 1;
      else if (stripped[i] === "}") depth -= 1;
      if (depth === 0) {
        end = i;
        break;
      }
    }
    const vars = new Map<string, string>();
    for (const m of stripped.slice(start, end).matchAll(/(--[a-z0-9-]+)\s*:\s*([^;]+);/gi)) {
      if (m[1] && m[2]) vars.set(m[1], m[2].trim());
    }
    return vars;
  }

  afterEach(() => {
    document.documentElement.removeAttribute("data-theme");
    for (const name of injectedVars.splice(0)) {
      document.documentElement.style.removeProperty(name);
    }
    document.documentElement.style.removeProperty("--terminal-bg");
    document.documentElement.style.removeProperty("--terminal-fg");
    document.documentElement.style.removeProperty("--terminal-ansi-2");
  });

  it("将 CSS Color 4 空格 rgb(r g b / a)（含百分比 alpha）归一化为 xterm 可解析的 rgba()", () => {
    expect(normalizeXtermColor("rgb(15 118 110 / 0.18)")).toBe("rgba(15, 118, 110, 0.18)");
    expect(normalizeXtermColor("rgb(45 212 191 / 24%)")).toBe("rgba(45, 212, 191, 0.24)");
    expect(normalizeXtermColor("rgb(15 23 42)")).toBe("rgb(15, 23, 42)");
    expect(normalizeXtermColor("#F6F8FB")).toBe("#F6F8FB");
    expect(normalizeXtermColor("rgba(15, 118, 110, 0.18)")).toBe("rgba(15, 118, 110, 0.18)");
  });

  it("真仓 styles.css 亮/暗终端与滚动条变量经归一化后被 xterm ThemeService 完整解析且无默认白底回退", () => {
    const origMatchMedia = window.matchMedia;
    const origGetContext = HTMLCanvasElement.prototype.getContext;
    window.matchMedia = vi.fn().mockReturnValue({
      matches: false,
      media: "",
      onchange: null,
      addEventListener: vi.fn(),
      removeEventListener: vi.fn(),
      addListener: vi.fn(),
      removeListener: vi.fn(),
      dispatchEvent: vi.fn(),
    });
    HTMLCanvasElement.prototype.getContext = vi.fn().mockReturnValue({
      fillRect: vi.fn(),
      clearRect: vi.fn(),
      getImageData: () => ({ data: new Uint8ClampedArray(4) }),
      putImageData: vi.fn(),
      createImageData: () => [],
      setTransform: vi.fn(),
      drawImage: vi.fn(),
      save: vi.fn(),
      fillText: vi.fn(),
      restore: vi.fn(),
      beginPath: vi.fn(),
      moveTo: vi.fn(),
      lineTo: vi.fn(),
      closePath: vi.fn(),
      stroke: vi.fn(),
      translate: vi.fn(),
      scale: vi.fn(),
      rotate: vi.fn(),
      arc: vi.fn(),
      fill: vi.fn(),
      measureText: () => ({ width: 8 }),
      transform: vi.fn(),
      rect: vi.fn(),
      clip: vi.fn(),
    }) as unknown as typeof HTMLCanvasElement.prototype.getContext;

    const cases: Array<{ block: string; expectedSelectionCss: string; expectedSelectionHex: string }> = [
      {
        block: ":root",
        expectedSelectionCss: "rgba(15, 118, 110, 0.18)",
        expectedSelectionHex: "#0f766e2e",
      },
      {
        block: ':root[data-theme="dark"]',
        expectedSelectionCss: "rgba(45, 212, 191, 0.24)",
        expectedSelectionHex: "#2dd4bf3d",
      },
    ];

    try {
      const readResolvedThemeColors = (term: Terminal) =>
        (
          term as unknown as {
            _core?: {
              _themeService?: {
                colors?: {
                  selectionBackgroundTransparent?: { css?: string };
                  scrollbarSliderBackground?: { css?: string };
                };
              };
            };
          }
        )._core?._themeService?.colors;

      // 负向回归验证：未归一化的 CSS Color 4 空格语法会被 xterm ThemeService 静默退化为默认半透明白底。
      const rawHost = document.createElement("div");
      document.body.appendChild(rawHost);
      const rawTerm = new Terminal({
        cols: 40,
        rows: 10,
        theme: { selectionBackground: "rgb(15 118 110 / 0.18)" },
      });
      try {
        rawTerm.open(rawHost);
        expect(readResolvedThemeColors(rawTerm)?.selectionBackgroundTransparent?.css).toBe(
          "rgba(255, 255, 255, 0.3)",
        );
      } finally {
        rawTerm.dispose();
        rawHost.remove();
      }

      for (const item of cases) {
        const vars = extractCssBlock(STYLES_SOURCE, item.block);
        for (const [name, value] of vars) {
          if (name.startsWith("--terminal-") || name.startsWith("--scrollbar-thumb")) {
            document.documentElement.style.setProperty(name, value);
            injectedVars.push(name);
          }
        }

        const theme = readTerminalThemeFromCss();
        expect(theme.selectionBackground).toBe(item.expectedSelectionCss);
        expect(theme.scrollbarSliderBackground).toMatch(/^rgba\(\d+, \d+, \d+, [\d.]+\)$/);
        expect(theme.scrollbarSliderHoverBackground).toMatch(/^rgba\(\d+, \d+, \d+, [\d.]+\)$/);

        const host = document.createElement("div");
        document.body.appendChild(host);
        const term = new Terminal({ cols: 40, rows: 10, theme });
        try {
          term.open(host);
          const resolved = readResolvedThemeColors(term);
          expect(resolved?.selectionBackgroundTransparent?.css).toBe(item.expectedSelectionHex);
          expect(resolved?.scrollbarSliderBackground?.css).toMatch(/^#[0-9a-f]{8}$/i);
        } finally {
          term.dispose();
          host.remove();
          for (const name of injectedVars.splice(0)) {
            document.documentElement.style.removeProperty(name);
          }
        }
      }
    } finally {
      window.matchMedia = origMatchMedia;
      HTMLCanvasElement.prototype.getContext = origGetContext;
    }
  });

  it("从文档根计算样式构建 ITheme，并在 data-theme 切换时实时回调", async () => {
    document.documentElement.style.setProperty("--terminal-bg", "#F6F8FB");
    document.documentElement.style.setProperty("--terminal-fg", "#1A1E26");
    document.documentElement.style.setProperty("--terminal-ansi-2", "#146C34");

    const initial = readTerminalThemeFromCss();
    expect(initial.background).toBe("#F6F8FB");
    expect(initial.foreground).toBe("#1A1E26");
    expect(initial.green).toBe("#146C34");
    expect(initial.cursorAccent).toBe("#F6F8FB");

    const onChange = vi.fn();
    const unsubscribe = subscribeTerminalThemeChanges(onChange);

    document.documentElement.style.setProperty("--terminal-bg", "#12151C");
    document.documentElement.dataset.theme = "dark";
    await new Promise((resolve) => setTimeout(resolve, 0));

    expect(onChange).toHaveBeenCalledTimes(1);
    expect(onChange.mock.calls[0]?.[0]).toMatchObject({ background: "#12151C" });
    unsubscribe();
  });
});
