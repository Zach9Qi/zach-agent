import { act, render, screen, waitFor, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { afterEach, describe, expect, it, vi } from "vitest";

import type { ThemePreference } from "@/lib/theme";
import type { SessionSummaryDto } from "@/types/ipc-chat";

import { groupSessionsByDate } from "./session-groups";
import { SessionList } from "./SessionList";
import { Sidebar } from "./Sidebar";
import { TitleBar } from "./TitleBar";
import { useWindowBackground } from "./use-window-background";

interface TauriTestWindow extends Window {
  isTauri?: boolean;
  __TAURI_INTERNALS__?: {
    invoke: (cmd: string, args?: unknown) => Promise<unknown>;
    metadata: {
      currentWindow: { label: string };
      currentWebview: { label: string; windowLabel: string };
    };
  };
}

afterEach(() => {
  const win = window as TauriTestWindow;
  delete win.isTauri;
  delete win.__TAURI_INTERNALS__;
});

function makeSession(overrides: Partial<SessionSummaryDto> & { id: string; title: string }): SessionSummaryDto {
  return {
    approvalMode: "auto_edit",
    createdAtMs: 1_733_100_000_000,
    updatedAtMs: 1_733_100_000_000,
    isActive: false,
    ...overrides,
  };
}

describe("TitleBar 跨平台顶栏", () => {
  it("T-055 trailing 插槽渲染在标题之后、窗口三键之前", () => {
    render(
      <TitleBar
        title="会话"
        platform="windows"
        isDesktop
        trailing={<span data-testid="trailing-slot">缓存命中 47%</span>}
      />,
    );
    const banner = screen.getByRole("banner");
    const title = within(banner).getByText("会话");
    const slot = within(banner).getByTestId("trailing-slot");
    const minBtn = within(banner).getByRole("button", { name: "最小化" });
    expect(title.compareDocumentPosition(slot) & Node.DOCUMENT_POSITION_FOLLOWING).toBeTruthy();
    expect(slot.compareDocumentPosition(minBtn) & Node.DOCUMENT_POSITION_FOLLOWING).toBeTruthy();
  });

  it("Windows 桌面端渲染最小化、最大化/还原、关闭三键并同步最大化状态", async () => {
    let maximized = false;
    const invoke = vi.fn().mockImplementation((cmd: string) => {
      if (cmd === "plugin:window|toggle_maximize") {
        maximized = !maximized;
        return Promise.resolve(undefined);
      }
      if (cmd === "plugin:window|is_maximized") {
        return Promise.resolve(maximized);
      }
      return Promise.resolve(undefined);
    });
    const win = window as TauriTestWindow;
    win.isTauri = true;
    win.__TAURI_INTERNALS__ = {
      invoke,
      metadata: {
        currentWindow: { label: "main" },
        currentWebview: { label: "main", windowLabel: "main" },
      },
    };

    render(<TitleBar title="新对话" platform="windows" isDesktop />);

    const banner = screen.getByRole("banner");
    expect(banner).toHaveAttribute("data-tauri-drag-region");

    const minBtn = screen.getByRole("button", { name: "最小化" });
    const maxBtn = screen.getByRole("button", { name: "最大化" });
    const closeBtn = screen.getByRole("button", { name: "关闭" });

    expect(minBtn).not.toHaveAttribute("data-tauri-drag-region");
    // 三个窗口控制图标共享同一 12×12 视口，确保视觉尺寸协调。
    for (const btn of [minBtn, maxBtn, closeBtn]) {
      const svg = btn.querySelector("svg");
      expect(svg).not.toBeNull();
      expect(svg).toHaveAttribute("viewBox", "0 0 12 12");
    }
    // 未最大化时为单框 Maximize 图标（仅 1 个 rect，无后置重叠 path）。
    expect(maxBtn.querySelectorAll("svg rect")).toHaveLength(1);
    expect(maxBtn.querySelectorAll("svg path")).toHaveLength(0);

    await userEvent.setup({ delay: null }).click(minBtn);
    await userEvent.setup({ delay: null }).click(maxBtn);

    // 点击最大化后切换为“还原”与重叠双框图标（前置 rect + 右上探出 path）。
    const restoreBtn = await screen.findByRole("button", { name: "还原" });
    expect(restoreBtn.querySelectorAll("svg rect")).toHaveLength(1);
    expect(restoreBtn.querySelectorAll("svg path")).toHaveLength(1);

    // 模拟外部窗口缩放（如双击标题栏或 Windows 贴边还原）触发 resize，状态自动回落为“最大化”。
    maximized = false;
    act(() => {
      window.dispatchEvent(new Event("resize"));
    });
    expect(await screen.findByRole("button", { name: "最大化" })).toBeInTheDocument();

    await userEvent.setup({ delay: null }).click(closeBtn);

    const actionCommands = invoke.mock.calls
      .map(([cmd]) => cmd)
      .filter((cmd) => cmd !== "plugin:window|is_maximized");
    expect(actionCommands).toEqual([
      "plugin:window|minimize",
      "plugin:window|toggle_maximize",
      "plugin:window|close",
    ]);
  });

  it("窗口在途查询合并：防抖命中在途查询时不并发，落定后补发最终状态", async () => {
    vi.useFakeTimers();
    try {
      const resolvers: Array<(value: boolean) => void> = [];
      const invoke = vi.fn().mockImplementation((cmd: string) => {
        if (cmd === "plugin:window|is_maximized") {
          return new Promise<boolean>((resolve) => {
            resolvers.push(resolve);
          });
        }
        return Promise.resolve(undefined);
      });
      const win = window as TauriTestWindow;
      win.isTauri = true;
      win.__TAURI_INTERNALS__ = {
        invoke,
        metadata: {
          currentWindow: { label: "main" },
          currentWebview: { label: "main", windowLabel: "main" },
        },
      };

      render(<TitleBar title="新对话" platform="windows" isDesktop />);
      expect(resolvers).toHaveLength(1);

      // 首次查询尚在途中时连续触发多次 resize 并推进越过 80ms 防抖，命中 inFlight -> pending=true 且不并发发第 2 条 IPC。
      act(() => {
        window.dispatchEvent(new Event("resize"));
        window.dispatchEvent(new Event("resize"));
        window.dispatchEvent(new Event("resize"));
        vi.advanceTimersByTime(100);
      });
      expect(resolvers).toHaveLength(1);

      // 首次查询落定后立即（无需再推进定时器）由 pending 分支补发唯一 1 次尾随查询并采用最新结果。
      await act(async () => {
        resolvers[0]?.(false);
        await Promise.resolve();
      });
      expect(resolvers).toHaveLength(2);

      await act(async () => {
        resolvers[1]?.(true);
        await Promise.resolve();
      });
      expect(screen.getByRole("button", { name: "还原" })).toBeInTheDocument();
    } finally {
      vi.useRealTimers();
    }
  });

  it("组件卸载时注销 resize 监听并清理挂起防抖定时器、在途与待补发查询", async () => {
    vi.useFakeTimers();
    try {
      const resolvers: Array<(value: boolean) => void> = [];
      const invoke = vi.fn().mockImplementation((cmd: string) => {
        if (cmd === "plugin:window|is_maximized") {
          return new Promise<boolean>((resolve) => {
            resolvers.push(resolve);
          });
        }
        return Promise.resolve(undefined);
      });
      const win = window as TauriTestWindow;
      win.isTauri = true;
      win.__TAURI_INTERNALS__ = {
        invoke,
        metadata: {
          currentWindow: { label: "main" },
          currentWebview: { label: "main", windowLabel: "main" },
        },
      };

      const { unmount } = render(<TitleBar title="新对话" platform="windows" isDesktop />);
      expect(resolvers).toHaveLength(1);

      // 在途查询未完成时挂起 80ms resize 防抖定时器，随后立即卸载组件。
      act(() => {
        window.dispatchEvent(new Event("resize"));
      });
      unmount();

      // 卸载后推进时间越过防抖窗口、完成旧 Promise 并继续派发 resize，均不得触发任何后续 IPC。
      await act(async () => {
        vi.advanceTimersByTime(150);
        resolvers[0]?.(true);
        await Promise.resolve();
        window.dispatchEvent(new Event("resize"));
        vi.advanceTimersByTime(150);
        await Promise.resolve();
      });
      expect(invoke.mock.calls.filter(([cmd]) => cmd === "plugin:window|is_maximized")).toHaveLength(1);
    } finally {
      vi.useRealTimers();
    }
  });

  it("受控模式下复用外部 isMaximized/onToggleMaximize 且不发起重复窗口查询", async () => {
    const invoke = vi.fn().mockResolvedValue(false);
    const onToggleMaximize = vi.fn();
    const win = window as TauriTestWindow;
    win.isTauri = true;
    win.__TAURI_INTERNALS__ = {
      invoke,
      metadata: {
        currentWindow: { label: "main" },
        currentWebview: { label: "main", windowLabel: "main" },
      },
    };

    render(
      <TitleBar
        title="设置"
        platform="windows"
        isDesktop
        isMaximized
        onToggleMaximize={onToggleMaximize}
      />,
    );

    const restoreBtn = screen.getByRole("button", { name: "还原" });
    expect(restoreBtn.querySelectorAll("svg rect")).toHaveLength(1);
    expect(restoreBtn.querySelectorAll("svg path")).toHaveLength(1);

    act(() => {
      window.dispatchEvent(new Event("resize"));
    });
    await userEvent.setup({ delay: null }).click(restoreBtn);

    expect(onToggleMaximize).toHaveBeenCalledOnce();
    expect(invoke).not.toHaveBeenCalled();
  });

  it("macOS 隐藏三键、不触发窗口控制 IPC，统一顶栏左侧保留 72px 安全距与侧栏开关", async () => {
    const invoke = vi.fn().mockResolvedValue(false);
    const win = window as TauriTestWindow;
    win.isTauri = true;
    win.__TAURI_INTERNALS__ = {
      invoke,
      metadata: {
        currentWindow: { label: "main" },
        currentWebview: { label: "main", windowLabel: "main" },
      },
    };
    const onToggleSidebar = vi.fn();
    render(
      <TitleBar
        title="新对话"
        platform="macos"
        isDesktop
        sidebar={{ collapsed: true, onToggle: onToggleSidebar }}
      />,
    );

    const banner = screen.getByRole("banner");
    expect(banner).toHaveAttribute("data-tauri-drag-region");
    expect(screen.queryByRole("button", { name: "最小化" })).not.toBeInTheDocument();
    expect(screen.queryByRole("button", { name: "最大化" })).not.toBeInTheDocument();
    expect(screen.queryByRole("button", { name: "关闭" })).not.toBeInTheDocument();

    act(() => {
      window.dispatchEvent(new Event("resize"));
    });
    expect(invoke).not.toHaveBeenCalled();

    const expandButton = screen.getByRole("button", { name: "展开侧栏" });
    await userEvent.setup({ delay: null }).click(expandButton);
    expect(onToggleSidebar).toHaveBeenCalledOnce();
  });

  it("非 Tauri 浏览器预览自动隐藏三键", () => {
    render(<TitleBar title="新对话" platform={null} isDesktop={false} />);

    expect(screen.queryByRole("button", { name: "最小化" })).not.toBeInTheDocument();
    expect(screen.queryByRole("button", { name: "最大化" })).not.toBeInTheDocument();
    expect(screen.queryByRole("button", { name: "关闭" })).not.toBeInTheDocument();
  });

  it("T-087 rightPaneToggle 仅在传入时渲染，位于三键之前并按平台展示快捷键提示与活跃指示点", async () => {
    const onToggle = vi.fn();
    const { rerender } = render(<TitleBar title="新对话" platform="windows" isDesktop />);
    expect(screen.queryByRole("button", { name: /右侧面板/ })).not.toBeInTheDocument();

    rerender(
      <TitleBar
        title="新对话"
        platform="windows"
        isDesktop
        rightPaneToggle={{ open: false, hasActivity: true, onToggle }}
      />,
    );
    const toggleBtn = screen.getByRole("button", { name: "展开右侧面板" });
    const minBtn = screen.getByRole("button", { name: "最小化" });
    expect(toggleBtn).toHaveAttribute("aria-expanded", "false");
    expect(toggleBtn).toHaveAttribute("title", "展开右侧面板 (Ctrl+J)");
    expect(toggleBtn.compareDocumentPosition(minBtn) & Node.DOCUMENT_POSITION_FOLLOWING).toBeTruthy();
    expect(within(toggleBtn).getByLabelText("右侧面板有活跃任务")).toBeInTheDocument();

    await userEvent.setup({ delay: null }).click(toggleBtn);
    expect(onToggle).toHaveBeenCalledOnce();

    rerender(
      <TitleBar
        title="新对话"
        platform="macos"
        isDesktop
        rightPaneToggle={{ open: true, dock: "bottom", onToggle }}
      />,
    );
    const closeToggle = screen.getByRole("button", { name: "收起底部面板" });
    expect(closeToggle).toHaveAttribute("aria-expanded", "true");
    expect(closeToggle).toHaveAttribute("title", "收起底部面板 (⌘J)");
    expect(within(closeToggle).queryByLabelText("底部面板有活跃任务")).toBeNull();
  });
});

describe("groupSessionsByDate 本地日期分组", () => {
  it("按本地零点准确切分今天、昨天、更早，处理跨月跨年并保持组内原序", () => {
    // 2026-01-01 09:30 本地时间：昨天是 2025-12-31，更早是 2025-12-30 及以前。
    const now = new Date(2026, 0, 1, 9, 30, 0);
    const todayMidnight = new Date(2026, 0, 1, 0, 0, 0).getTime();
    const yesterdayEnd = new Date(2025, 11, 31, 23, 59, 59).getTime();
    const yesterdayMidnight = new Date(2025, 11, 31, 0, 0, 0).getTime();
    const earlierEnd = new Date(2025, 11, 30, 23, 59, 59).getTime();

    const sessions = [
      makeSession({ id: "s1", title: "今天较新", updatedAtMs: now.getTime() }),
      makeSession({ id: "s2", title: "今天零点", updatedAtMs: todayMidnight }),
      makeSession({ id: "s3", title: "昨天深夜", updatedAtMs: yesterdayEnd }),
      makeSession({ id: "s4", title: "昨天零点", updatedAtMs: yesterdayMidnight }),
      makeSession({ id: "s5", title: "去年底", updatedAtMs: earlierEnd }),
    ];

    const groups = groupSessionsByDate(sessions, now);
    expect(groups.map((g) => g.label)).toEqual(["今天", "昨天", "更早"]);
    expect(groups[0]?.sessions.map((s) => s.id)).toEqual(["s1", "s2"]);
    expect(groups[1]?.sessions.map((s) => s.id)).toEqual(["s3", "s4"]);
    expect(groups[2]?.sessions.map((s) => s.id)).toEqual(["s5"]);
  });

  it("空分组不输出", () => {
    const now = new Date(2026, 5, 15, 12, 0, 0);
    const earlierOnly = [
      makeSession({ id: "old", title: "早期会话", updatedAtMs: new Date(2026, 5, 10, 8, 0, 0).getTime() }),
    ];
    const groups = groupSessionsByDate(earlierOnly, now);
    expect(groups.map((g) => g.label)).toEqual(["更早"]);
  });
});

describe("Sidebar 与 SessionList 左栏交互与对比度防退化", () => {
  it("底部不渲染未开放占位且新建会话与设置入口可用", async () => {
    const onNewSession = vi.fn();
    const onSelectSession = vi.fn();
    const onRenameSession = vi.fn(async () => true);
    const onDeleteSession = vi.fn(async () => true);
    const onOpenSettings = vi.fn();

    render(
      <Sidebar
        view="chat"
        sessions={[]}
        selectedSessionId={null}
        onNewSession={onNewSession}
        onSelectSession={onSelectSession}
        onRenameSession={onRenameSession}
        onDeleteSession={onDeleteSession}
        onOpenSettings={onOpenSettings}
      />,
    );

    expect(screen.getByRole("navigation", { name: "侧栏" })).toBeInTheDocument();

    // T-062：未开放模块不显示灰置的“后续版本”占位项，底栏仅保留可用的“设置”入口。
    for (const label of ["知识库", "插件", "用量与审计"]) {
      expect(screen.queryByRole("button", { name: new RegExp(label) })).not.toBeInTheDocument();
    }
    expect(screen.queryByText("后续版本")).not.toBeInTheDocument();

    await userEvent.setup({ delay: null }).click(screen.getByRole("button", { name: "新建会话" }));
    expect(onNewSession).toHaveBeenCalledOnce();

    const settingsBtn = screen.getByRole("button", { name: "设置" });
    expect(settingsBtn).toBeEnabled();
    await userEvent.setup({ delay: null }).click(settingsBtn);
    expect(onOpenSettings).toHaveBeenCalledOnce();
  });

  it("渲染时间分组、中性选中态、运行态呼吸点与行内重命名及删除轻确认", async () => {
    const now = new Date(2026, 11, 2, 15, 0, 0);
    const sessions = [
      makeSession({
        id: "s-today-active",
        title: "运行中会话",
        updatedAtMs: new Date(2026, 11, 2, 14, 0, 0).getTime(),
        isActive: true,
      }),
      makeSession({
        id: "s-yesterday",
        title: "昨天的架构讨论",
        updatedAtMs: new Date(2026, 11, 1, 18, 0, 0).getTime(),
      }),
      makeSession({
        id: "s-earlier",
        title: "更早的调研",
        updatedAtMs: new Date(2026, 10, 20, 10, 0, 0).getTime(),
      }),
    ];

    const onSelect = vi.fn();
    const onRename = vi.fn(async (_id: string, title: string) => title.trim().length > 0);
    const onDelete = vi.fn(async () => true);

    render(
      <SessionList
        sessions={sessions}
        selectedSessionId="s-yesterday"
        now={now}
        onSelectSession={onSelect}
        onRenameSession={onRename}
        onDeleteSession={onDelete}
      />,
    );

    expect(screen.getByRole("region", { name: "今天" })).toBeInTheDocument();
    expect(screen.getByRole("region", { name: "昨天" })).toBeInTheDocument();
    expect(screen.getByRole("region", { name: "更早" })).toBeInTheDocument();

    expect(document.querySelector("[data-session-id='s-yesterday']")).not.toBeNull();
    expect(screen.getByRole("button", { name: "昨天的架构讨论" })).toHaveAttribute("aria-current", "true");

    // 运行中会话显示状态指示且禁用删除按钮。
    const activeRow = document.querySelector("[data-session-id='s-today-active']") as HTMLElement;
    expect(within(activeRow).getByLabelText("正在生成")).toBeInTheDocument();
    const activeDeleteBtn = within(activeRow).getByRole("button", { name: "删除会话：运行中会话" });
    expect(activeDeleteBtn).toBeDisabled();
    expect(activeDeleteBtn).toHaveAttribute("title", "生成中不可删除");

    // 点击会话触发切换回调。
    await userEvent.setup({ delay: null }).click(screen.getByRole("button", { name: "更早的调研" }));
    expect(onSelect).toHaveBeenCalledWith("s-earlier");

    // 行内重命名：先测 Escape 取消，再测非法标题保留输入框，最后提交合法标题。
    await userEvent.setup({ delay: null }).click(screen.getByRole("button", { name: "重命名会话：昨天的架构讨论" }));
    const renameInput = screen.getByLabelText("编辑会话标题");
    expect(renameInput).toHaveValue("昨天的架构讨论");
    await userEvent.setup({ delay: null }).keyboard("{Escape}");
    expect(screen.queryByLabelText("编辑会话标题")).not.toBeInTheDocument();

    await userEvent.setup({ delay: null }).click(screen.getByRole("button", { name: "重命名会话：昨天的架构讨论" }));
    const input2 = screen.getByLabelText("编辑会话标题");
    await userEvent.setup({ delay: null }).clear(input2);
    await userEvent.setup({ delay: null }).type(input2, "   {enter}");
    expect(onRename).toHaveBeenCalledWith("s-yesterday", "   ");
    // 失败时保留编辑框便于修正。
    expect(screen.getByLabelText("编辑会话标题")).toBeInTheDocument();

    await userEvent.setup({ delay: null }).clear(input2);
    await userEvent.setup({ delay: null }).type(input2, "新架构讨论{enter}");
    expect(onRename).toHaveBeenCalledWith("s-yesterday", "新架构讨论");
    expect(screen.queryByLabelText("编辑会话标题")).not.toBeInTheDocument();

    // 行内删除轻确认：先取消，再确认删除。
    await userEvent.setup({ delay: null }).click(screen.getByRole("button", { name: "删除会话：更早的调研" }));
    expect(screen.getByText("删除此会话？")).toBeInTheDocument();
    await userEvent.setup({ delay: null }).click(screen.getByRole("button", { name: "取消删除" }));
    expect(screen.queryByText("删除此会话？")).not.toBeInTheDocument();
    expect(onDelete).not.toHaveBeenCalled();

    await userEvent.setup({ delay: null }).click(screen.getByRole("button", { name: "删除会话：更早的调研" }));
    await userEvent.setup({ delay: null }).click(screen.getByRole("button", { name: "确认删除" }));
    expect(onDelete).toHaveBeenCalledWith("s-earlier");
  });

  it("左栏内联错误以 role=alert 呈现错误文案（左栏底色对比度由 design-guard 与 E2E 守卫）", () => {
    render(
      <SessionList
        sessions={[]}
        selectedSessionId={null}
        error={{ code: "INVALID_INPUT", message: "会话标题不能为空", retryable: false }}
        onSelectSession={vi.fn()}
        onRenameSession={vi.fn(async () => true)}
        onDeleteSession={vi.fn(async () => true)}
      />,
    );

    const alert = screen.getByRole("alert");
    expect(alert).toHaveTextContent("会话标题不能为空");
  });

  it("重命名失败解除禁用后恢复输入框焦点，取消重命名或取消删除后焦点归还至对应会话行", async () => {
    const now = new Date(2026, 11, 2, 15, 0, 0);
    const sessions = [
      makeSession({
        id: "s-focus",
        title: "焦点管理测试会话",
        updatedAtMs: now.getTime(),
      }),
    ];
    let allowRename = false;
    const onRename = vi.fn(async () => {
      await Promise.resolve();
      return allowRename;
    });

    render(
      <SessionList
        sessions={sessions}
        selectedSessionId="s-focus"
        now={now}
        onSelectSession={vi.fn()}
        onRenameSession={onRename}
        onDeleteSession={vi.fn(async () => true)}
      />,
    );

    const user = userEvent.setup({ delay: null });

    // 1. 重命名失败后 submitting 恢复 false 且输入框保持可交互聚焦状态（commitRename 为异步提交）。
    await user.click(screen.getByRole("button", { name: "重命名会话：焦点管理测试会话" }));
    const input = screen.getByLabelText("编辑会话标题");
    expect(input).toHaveFocus();
    await user.clear(input);
    await user.type(input, "   {enter}");
    await waitFor(() => {
      expect(onRename).toHaveBeenCalledOnce();
      expect(input).not.toBeDisabled();
      expect(input).toHaveFocus();
    });

    // 2. Escape 取消重命名后焦点归还到该会话行主按钮而非落回 body。
    await user.keyboard("{Escape}");
    expect(screen.getByRole("button", { name: "焦点管理测试会话" })).toHaveFocus();

    // 3. 取消删除轻确认后焦点归还到该会话行主按钮。
    await user.click(screen.getByRole("button", { name: "删除会话：焦点管理测试会话" }));
    expect(screen.getByRole("button", { name: "取消删除" })).toHaveFocus();
    await user.click(screen.getByRole("button", { name: "取消删除" }));
    expect(screen.getByRole("button", { name: "焦点管理测试会话" })).toHaveFocus();

    // 4. 重命名成功后焦点同样归还到对应会话行（commitRename 为异步提交，需等待 Promise 与 effect 落定）。
    allowRename = true;
    await user.click(screen.getByRole("button", { name: "重命名会话：焦点管理测试会话" }));
    await user.keyboard("{Enter}");
    await waitFor(() => {
      expect(screen.getByRole("button", { name: "焦点管理测试会话" })).toHaveFocus();
    });
  });
});

function WindowBackgroundProbe({ enabled, theme }: { enabled: boolean; theme: ThemePreference }) {
  useWindowBackground(enabled, theme);
  return null;
}

describe("useWindowBackground 原生窗口画布底色同步", () => {
  it("非桌面态零 IPC，桌面态按显式主题与系统深浅色变化同步窗口和 WebView 底色", async () => {
    const invoke = vi.fn().mockResolvedValue(undefined);
    const win = window as TauriTestWindow;
    win.isTauri = true;
    win.__TAURI_INTERNALS__ = {
      invoke,
      metadata: {
        currentWindow: { label: "main" },
        currentWebview: { label: "main", windowLabel: "main" },
      },
    };

    const listeners = new Set<() => void>();
    let systemDark = false;
    const originalMatchMedia = window.matchMedia;
    Object.defineProperty(window, "matchMedia", {
      configurable: true,
      writable: true,
      value: (query: string) =>
        ({
          matches: query === "(prefers-color-scheme: dark)" && systemDark,
          media: query,
          onchange: null,
          addEventListener: (_type: string, listener: () => void) => {
            listeners.add(listener);
          },
          removeEventListener: (_type: string, listener: () => void) => {
            listeners.delete(listener);
          },
          addListener: vi.fn(),
          removeListener: vi.fn(),
          dispatchEvent: vi.fn(),
        }) as unknown as MediaQueryList,
    });

    try {
      const { rerender, unmount } = render(<WindowBackgroundProbe enabled={false} theme="system" />);
      expect(invoke).not.toHaveBeenCalled();

      rerender(<WindowBackgroundProbe enabled theme="system" />);
      await waitFor(() => {
        const bgCalls = invoke.mock.calls.filter(
          ([cmd]) => cmd === "plugin:webview|set_webview_background_color",
        );
        expect(bgCalls.at(-1)?.[1]).toEqual({ label: "main", value: "#EEF1F5" });
      });

      // 系统深浅色切换后自动同步暗色外壳底座底色。
      systemDark = true;
      act(() => {
        for (const listener of listeners) listener();
      });
      await waitFor(() => {
        const bgCalls = invoke.mock.calls.filter(
          ([cmd]) => cmd === "plugin:webview|set_webview_background_color",
        );
        expect(bgCalls.at(-1)?.[1]).toEqual({ label: "main", value: "#101216" });
      });

      // 显式切回亮色后注销系统主题监听并同步亮色底色。
      rerender(<WindowBackgroundProbe enabled theme="light" />);
      expect(listeners.size).toBe(0);
      await waitFor(() => {
        const bgCalls = invoke.mock.calls.filter(
          ([cmd]) => cmd === "plugin:webview|set_webview_background_color",
        );
        expect(bgCalls.at(-1)?.[1]).toEqual({ label: "main", value: "#EEF1F5" });
      });

      unmount();
    } finally {
      Object.defineProperty(window, "matchMedia", {
        configurable: true,
        writable: true,
        value: originalMatchMedia,
      });
    }
  });

  it("快速连续切主题走串行合并防乱序，IPC 失败不污染缓存并允许后续重试", async () => {
    const windowResolvers: Array<{ value: string; resolve: () => void; reject: (err: Error) => void }> = [];
    const appliedWebviewColors: string[] = [];
    const invoke = vi.fn().mockImplementation((cmd: string, args?: { value?: string }) => {
      if (cmd === "plugin:window|set_background_color") {
        return new Promise<void>((resolve, reject) => {
          windowResolvers.push({ value: String(args?.value ?? ""), resolve, reject });
        });
      }
      if (cmd === "plugin:webview|set_webview_background_color") {
        appliedWebviewColors.push(String(args?.value ?? ""));
      }
      return Promise.resolve(undefined);
    });
    const win = window as TauriTestWindow;
    win.isTauri = true;
    win.__TAURI_INTERNALS__ = {
      invoke,
      metadata: {
        currentWindow: { label: "main" },
        currentWebview: { label: "main", windowLabel: "main" },
      },
    };

    const { rerender } = render(<WindowBackgroundProbe enabled theme="light" />);
    expect(windowResolvers).toHaveLength(1);
    expect(windowResolvers[0]?.value).toBe("#EEF1F5");

    // 首次请求在途期间连续切换 Dark -> Light -> Dark，不并发派发，仅保留终态 Dark。
    rerender(<WindowBackgroundProbe enabled theme="dark" />);
    rerender(<WindowBackgroundProbe enabled theme="light" />);
    rerender(<WindowBackgroundProbe enabled theme="dark" />);
    expect(windowResolvers).toHaveLength(1);

    // 首次请求失败后仍继续刷出待同步的终态 Dark。
    await act(async () => {
      windowResolvers[0]?.reject(new Error("transient"));
      await Promise.resolve();
    });
    await waitFor(() => {
      expect(windowResolvers).toHaveLength(2);
    });
    expect(windowResolvers[1]?.value).toBe("#101216");

    await act(async () => {
      windowResolvers[1]?.resolve();
      await Promise.resolve();
    });
    expect(appliedWebviewColors).toEqual(["#101216"]);
  });

  it("两步背景同步半失败时失效缓存以便回切重同步，enabled 关闭时取消挂起同步", async () => {
    let failDarkWebview = true;
    let holdLightWindow: (() => void) | null = null;
    const invoke = vi.fn().mockImplementation((cmd: string, args?: { value?: string }) => {
      if (cmd === "plugin:webview|set_webview_background_color" && args?.value === "#101216" && failDarkWebview) {
        return Promise.reject(new Error("webview failed"));
      }
      if (cmd === "plugin:window|set_background_color" && args?.value === "#EEF1F5" && !failDarkWebview) {
        return new Promise<void>((resolve) => {
          holdLightWindow = resolve;
        });
      }
      return Promise.resolve(undefined);
    });
    const win = window as TauriTestWindow;
    win.isTauri = true;
    win.__TAURI_INTERNALS__ = {
      invoke,
      metadata: {
        currentWindow: { label: "main" },
        currentWebview: { label: "main", windowLabel: "main" },
      },
    };

    // 1. 亮色初始同步成功（#EEF1F5），切暗色时窗口成功但 WebView 拒绝（半失败）。
    const { rerender } = render(<WindowBackgroundProbe enabled theme="light" />);
    await waitFor(() => {
      expect(invoke.mock.calls.filter(([cmd]) => cmd === "plugin:webview|set_webview_background_color")).toHaveLength(1);
    });

    rerender(<WindowBackgroundProbe enabled theme="dark" />);
    await waitFor(() => {
      expect(invoke.mock.calls.filter(([cmd]) => cmd === "plugin:webview|set_webview_background_color")).toHaveLength(2);
    });

    // 2. 回切亮色：半失败已清空缓存，必须再次发起亮色双层同步而非被旧缓存短路。
    failDarkWebview = false;
    rerender(<WindowBackgroundProbe enabled theme="light" />);
    await waitFor(() => {
      expect(holdLightWindow).not.toBeNull();
    });

    // 3. 亮色同步在途期间切暗色并随即关闭 enabled，旧在途结束后不得在禁用态继续派发暗色 IPC。
    rerender(<WindowBackgroundProbe enabled theme="dark" />);
    rerender(<WindowBackgroundProbe enabled={false} theme="dark" />);
    const callsBeforeFinish = invoke.mock.calls.length;
    await act(async () => {
      holdLightWindow?.();
      await Promise.resolve();
      await Promise.resolve();
    });
    // 允许已完成的首步进入 webview 步骤，但不得再开启新的暗色 window 同步。
    expect(
      invoke.mock.calls
        .slice(callsBeforeFinish)
        .filter(([cmd, args]) => cmd === "plugin:window|set_background_color" && (args as { value?: string })?.value === "#101216"),
    ).toHaveLength(0);
  });

  it("useWindowMaximized 在连续高频 resize 期间防抖合并，点击最大化立即取消挂起防抖", async () => {
    vi.useFakeTimers();
    try {
      const invoke = vi.fn().mockResolvedValue(false);
      const win = window as TauriTestWindow;
      win.isTauri = true;
      win.__TAURI_INTERNALS__ = {
        invoke,
        metadata: {
          currentWindow: { label: "main" },
          currentWebview: { label: "main", windowLabel: "main" },
        },
      };

      render(<TitleBar title="新对话" platform="windows" isDesktop />);
      await act(async () => {
        await Promise.resolve();
      });
      expect(invoke.mock.calls.filter(([cmd]) => cmd === "plugin:window|is_maximized")).toHaveLength(1);

      // 模拟快速拖拽窗体期间每隔 20ms 连续触发 resize，不应在拖拽中途重复打 IPC。
      for (let i = 0; i < 5; i += 1) {
        act(() => {
          window.dispatchEvent(new Event("resize"));
          vi.advanceTimersByTime(20);
        });
      }
      expect(invoke.mock.calls.filter(([cmd]) => cmd === "plugin:window|is_maximized")).toHaveLength(1);

      // 停手越过 80ms 防抖窗口后补发唯一一次尾随查询。
      await act(async () => {
        vi.advanceTimersByTime(100);
        await Promise.resolve();
      });
      expect(invoke.mock.calls.filter(([cmd]) => cmd === "plugin:window|is_maximized")).toHaveLength(2);

      // 挂起 resize 防抖期间立即点击最大化按钮，应取消旧定时器不产生额外重复查询。
      act(() => {
        window.dispatchEvent(new Event("resize"));
      });
      await act(async () => {
        screen.getByRole("button", { name: "最大化" }).click();
        await Promise.resolve();
        await Promise.resolve();
      });
      expect(invoke.mock.calls.filter(([cmd]) => cmd === "plugin:window|is_maximized")).toHaveLength(3);

      await act(async () => {
        vi.advanceTimersByTime(150);
        await Promise.resolve();
      });
      expect(invoke.mock.calls.filter(([cmd]) => cmd === "plugin:window|is_maximized")).toHaveLength(3);
    } finally {
      vi.useRealTimers();
    }
  });
});
