import { Terminal } from "@xterm/xterm";
import { afterEach, describe, expect, it, vi } from "vitest";

import type { TerminalSessionDto } from "@/types/ipc-terminal";

import {
  installTerminalQueryBlocker,
  isRightPaneToggleKey,
  sanitizeTerminalUserInput,
  splitTerminalInputChunks,
} from "./terminal-input-filter";
import { readTerminalThemeFromCss, subscribeTerminalThemeChanges } from "./terminal-theme";
import {
  applyTerminalRegistryEvent,
  formatTerminalTabTitle,
  hasActiveTerminalActivity,
  resolveActiveTerminalId,
  selectVisibleTerminals,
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

  it("派生标签目录标题与活动标签回退", () => {
    expect(formatTerminalTabTitle(makeSession({ cwd: "C:\\Users\\demo\\zach-agent\\" }))).toBe("zach-agent");
    expect(formatTerminalTabTitle(makeSession({ cwd: "/", shellKind: "zsh" }))).toBe("zsh");
    expect(formatTerminalTabTitle(makeSession({ cwd: "C:\\", shellKind: "pwsh" }))).toBe("pwsh");

    const list = [makeSession({ terminalId: "t-1" }), makeSession({ terminalId: "t-2" })];
    expect(resolveActiveTerminalId(list, "t-2")).toBe("t-2");
    expect(resolveActiveTerminalId(list, "t-missing")).toBe("t-1");
    expect(resolveActiveTerminalId([], "t-1")).toBeNull();
  });
});

describe("terminal-theme：CSS 变量读取与主题实时订阅", () => {
  afterEach(() => {
    document.documentElement.removeAttribute("data-theme");
    document.documentElement.style.removeProperty("--terminal-bg");
    document.documentElement.style.removeProperty("--terminal-fg");
    document.documentElement.style.removeProperty("--terminal-ansi-2");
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
