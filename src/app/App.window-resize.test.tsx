import { act, fireEvent, render, screen, waitFor } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { afterEach, describe, expect, it, vi } from "vitest";

import {
  useRightPane,
  type RightPaneController,
} from "@/features/right-pane/state/use-right-pane";

import { App } from "./App";
import { resetDesktopTestEnv, setupDesktopMock } from "./tests/desktop-harness.test.helper";

afterEach(() => {
  resetDesktopTestEnv();
});

describe("App 桌面工作台：双停靠布局、1320px 互斥与窗口缩放", () => {
  const initialInnerWidth = window.innerWidth;
  const initialInnerHeight = window.innerHeight;

  function setWindowWidth(width: number) {
    Object.defineProperty(window, "innerWidth", { value: width, configurable: true });
  }

  function setWindowHeight(height: number) {
    Object.defineProperty(window, "innerHeight", { value: height, configurable: true });
  }

  afterEach(() => {
    setWindowWidth(initialInnerWidth);
    setWindowHeight(initialInnerHeight);
  });

  it("支持 Ctrl/Cmd+J 开关、1320px 双向互斥、底停靠与左栏并存及设置页往返保活", async () => {
    const user = userEvent.setup({ delay: null });
    setWindowWidth(1400);
    setWindowHeight(860);
    window.history.replaceState(null, "", "/?rightPanePreview=1");
    setupDesktopMock({ platform: "windows", apiKeyConfigured: true });
    render(<App />);
    await screen.findByRole("heading", { level: 1, name: "开始新对话" });

    // 冷启动默认收起，宽屏（>= 1320px）按 Ctrl+J 展开并保留左栏（三栏并存）。
    expect(screen.queryByRole("complementary", { name: "右侧工作面板" })).toBeNull();
    act(() => {
      window.dispatchEvent(new KeyboardEvent("keydown", { key: "j", ctrlKey: true, bubbles: true }));
    });
    const pane = await screen.findByRole("complementary", { name: "右侧工作面板" });
    expect(pane).toBeVisible();
    expect(screen.getByRole("navigation", { name: "侧栏" })).toBeVisible();

    // 在右栏输入内容后切入设置页：保活容器须显式挂 hidden + inert，设置页内 Ctrl+J 不误触发，返回对话后状态完整保留。
    const previewInput = await screen.findByLabelText("终端保活校验输入");
    await user.type(previewInput, "保持终端会话状态");
    await user.click(screen.getByRole("button", { name: "设置" }));
    await screen.findByRole("navigation", { name: "设置导航" });
    const chatContainer = document.querySelector("[data-workbench-chat]");
    expect(chatContainer).toHaveAttribute("hidden");
    expect(chatContainer).toHaveAttribute("inert");
    expect(screen.queryByRole("complementary", { name: "右侧工作面板" })).toBeNull();

    act(() => {
      window.dispatchEvent(new KeyboardEvent("keydown", { key: "j", ctrlKey: true, bubbles: true }));
    });
    await user.click(screen.getByRole("button", { name: "返回对话" }));
    expect(screen.getByRole("complementary", { name: "右侧工作面板" })).toBeVisible();
    expect(screen.getByLabelText("终端保活校验输入")).toHaveValue("保持终端会话状态");

    // 规则 ②：右停靠已展开时窗口缩窄跨过 1320px（1280px）自动收折左栏，拉宽回 >= 1320px 自动恢复左栏。
    act(() => {
      setWindowWidth(1280);
      window.dispatchEvent(new Event("resize"));
    });
    expect(screen.queryByRole("navigation", { name: "侧栏" })).toBeNull();
    expect(screen.getByRole("complementary", { name: "右侧工作面板" })).toBeVisible();

    act(() => {
      setWindowWidth(1400);
      window.dispatchEvent(new Event("resize"));
    });
    expect(screen.getByRole("navigation", { name: "侧栏" })).toBeVisible();
    expect(screen.getByRole("complementary", { name: "右侧工作面板" })).toBeVisible();

    // 再次缩窄跨过 1320px，切至底部停靠后自动恢复此前被动收折的左栏，二者和平并存。
    act(() => {
      setWindowWidth(1280);
      window.dispatchEvent(new Event("resize"));
    });
    expect(screen.queryByRole("navigation", { name: "侧栏" })).toBeNull();

    await user.click(screen.getByRole("button", { name: "停靠到底部" }));
    expect(screen.getByRole("complementary", { name: "底部工作面板" })).toBeVisible();
    expect(screen.getByRole("navigation", { name: "侧栏" })).toBeVisible();
    expect(screen.getByLabelText("终端保活校验输入")).toHaveValue("保持终端会话状态");

    // 在 1280px 下从底停靠切回右停靠：自动收折左栏。
    await user.click(screen.getByRole("button", { name: "停靠到右侧" }));
    expect(screen.queryByRole("navigation", { name: "侧栏" })).toBeNull();
    expect(screen.getByRole("complementary", { name: "右侧工作面板" })).toBeVisible();

    // 规则 ③：窄屏且右停靠展开态下点击「展开侧栏」自动互斥收起右栏。
    await user.click(screen.getByRole("button", { name: "展开侧栏" }));
    expect(screen.getByRole("navigation", { name: "侧栏" })).toBeVisible();
    expect(screen.queryByRole("complementary", { name: "右侧工作面板" })).toBeNull();

    // 规则 ①：窄屏下手动展开右栏自动收折左栏，收起右栏后被动收折的左栏自动恢复。
    await user.click(screen.getByRole("button", { name: "展开右侧面板" }));
    expect(screen.queryByRole("navigation", { name: "侧栏" })).toBeNull();
    expect(screen.getByRole("complementary", { name: "右侧工作面板" })).toBeVisible();
    expect(screen.getByLabelText("终端保活校验输入")).toHaveValue("保持终端会话状态");

    await user.click(screen.getByRole("button", { name: "收起右侧面板" }));
    expect(screen.queryByRole("complementary", { name: "右侧工作面板" })).toBeNull();
    expect(screen.getByRole("navigation", { name: "侧栏" })).toBeVisible();

    // 用户先手动收起左栏后，再在窄屏展开/收起右栏、切底停靠或拉宽至 1400px，均不得误覆盖手动收折态。
    await user.click(screen.getByRole("button", { name: "收起侧栏" }));
    expect(screen.queryByRole("navigation", { name: "侧栏" })).toBeNull();
    await user.click(screen.getByRole("button", { name: "展开右侧面板" }));
    await user.click(screen.getByRole("button", { name: "停靠到底部" }));
    expect(screen.queryByRole("navigation", { name: "侧栏" })).toBeNull();
    await user.click(screen.getByRole("button", { name: "停靠到右侧" }));
    act(() => {
      setWindowWidth(1400);
      window.dispatchEvent(new Event("resize"));
    });
    expect(screen.queryByRole("navigation", { name: "侧栏" })).toBeNull();
    await user.click(screen.getByRole("button", { name: "收起右侧面板" }));
    expect(screen.queryByRole("navigation", { name: "侧栏" })).toBeNull();
  });

  it("底部停靠方位与高度拖拽/双击复位持久化并在重挂后完整恢复", async () => {
    const user = userEvent.setup({ delay: null });
    setWindowWidth(1400);
    setWindowHeight(860);
    window.history.replaceState(null, "", "/?rightPanePreview=1");
    setupDesktopMock({ platform: "windows", apiKeyConfigured: true });
    const { unmount } = render(<App />);
    await screen.findByRole("heading", { level: 1, name: "开始新对话" });

    await user.click(screen.getByRole("button", { name: "展开右侧面板" }));
    await user.click(screen.getByRole("button", { name: "停靠到底部" }));
    expect(window.localStorage.getItem("zach-agent:right-pane-dock")).toBe("bottom");

    const hSep = await screen.findByRole("separator", { name: "调整底部面板高度" });
    expect(hSep).toHaveAttribute("aria-valuenow", "260");

    fireEvent.pointerDown(hSep, { button: 0, clientY: 500, pointerId: 1 });
    fireEvent.pointerMove(window, { clientY: 440 });
    fireEvent.pointerUp(window);
    expect(window.localStorage.getItem("zach-agent:right-pane-height")).toBe("320");
    expect(hSep).toHaveAttribute("aria-valuenow", "320");

    // 卸载重挂后仍恢复为底部停靠及 320px 偏好高，双击分隔手柄复位至 260px。
    unmount();
    render(<App />);
    await screen.findByRole("heading", { level: 1, name: "开始新对话" });
    await user.click(screen.getByRole("button", { name: "展开底部面板" }));
    const restoredSep = await screen.findByRole("separator", { name: "调整底部面板高度" });
    expect(restoredSep).toHaveAttribute("aria-valuenow", "320");

    await user.dblClick(restoredSep);
    expect(window.localStorage.getItem("zach-agent:right-pane-height")).toBe("260");
    expect(restoredSep).toHaveAttribute("aria-valuenow", "260");
  });

  it("窄屏钳位态单击或取消拖拽分隔线不覆写已保存偏好宽，宽屏恢复原宽", async () => {
    setWindowWidth(1400);
    window.history.replaceState(null, "", "/?rightPanePreview=1");
    setupDesktopMock({ platform: "windows", apiKeyConfigured: true });
    render(<App />);
    await screen.findByRole("heading", { level: 1, name: "开始新对话" });

    act(() => {
      window.dispatchEvent(new KeyboardEvent("keydown", { key: "j", ctrlKey: true, bubbles: true }));
    });
    const separator = await screen.findByRole("separator", { name: "调整右侧面板宽度" });

    // 在 1400px（默认 480px）拖拽加宽 100px 至 580px 并持久化。
    fireEvent.pointerDown(separator, { button: 0, clientX: 800, pointerId: 1 });
    fireEvent.pointerMove(window, { clientX: 700 });
    fireEvent.pointerUp(window);
    expect(window.localStorage.getItem("zach-agent:right-pane-width")).toBe("580");
    expect(separator).toHaveAttribute("aria-valuenow", "580");

    // 缩窄至 900px（左栏互斥收起，S = 888，动态钳位至 460px），零位移单击及拖拽取消均不得覆写 580px 偏好宽。
    act(() => {
      setWindowWidth(900);
      window.dispatchEvent(new Event("resize"));
    });
    expect(separator).toHaveAttribute("aria-valuenow", "460");

    fireEvent.pointerDown(separator, { button: 0, clientX: 660, pointerId: 2 });
    fireEvent.pointerUp(window);
    expect(window.localStorage.getItem("zach-agent:right-pane-width")).toBe("580");

    fireEvent.pointerDown(separator, { button: 0, clientX: 660, pointerId: 3 });
    fireEvent.pointerMove(window, { clientX: 700 });
    fireEvent.pointerCancel(window);
    expect(window.localStorage.getItem("zach-agent:right-pane-width")).toBe("580");

    // 拉宽回 1400px 后完整恢复 580px。
    act(() => {
      setWindowWidth(1400);
      window.dispatchEvent(new Event("resize"));
    });
    expect(separator).toHaveAttribute("aria-valuenow", "580");
  });

  it("在设置页切换深浅外观时同步更新原生窗口与 WebView 画布底色，右栏收起期间缩放再展开仍准确按当前窗宽互斥", async () => {
    const user = userEvent.setup({ delay: null });
    setWindowWidth(1280);
    window.history.replaceState(null, "", "/?rightPanePreview=1");
    const harness = setupDesktopMock({ platform: "windows", apiKeyConfigured: true });
    render(<App />);
    await screen.findByRole("heading", { level: 1, name: "开始新对话" });

    // 右栏收起时窗口缩窄至 960px 再展开右栏，应即时读取最新窗宽并触发 < 1320px 左栏互斥收折。
    act(() => {
      setWindowWidth(960);
      window.dispatchEvent(new Event("resize"));
    });
    await user.click(screen.getByRole("button", { name: "展开右侧面板" }));
    expect(screen.queryByRole("navigation", { name: "侧栏" })).toBeNull();
    expect(screen.getByRole("complementary", { name: "右侧工作面板" })).toBeVisible();

    // 切入设置页并切换深色主题，同步原生窗口与 WebView 外壳底座底色为 #101216。
    await user.click(screen.getByRole("button", { name: "展开侧栏" }));
    await user.click(screen.getByRole("button", { name: "设置" }));
    await user.click(await screen.findByRole("radio", { name: /深色/ }));

    await waitFor(() => {
      const windowBg = harness.invoke.mock.calls.filter(
        ([cmd]) => cmd === "plugin:window|set_background_color",
      );
      const webviewBg = harness.invoke.mock.calls.filter(
        ([cmd]) => cmd === "plugin:webview|set_webview_background_color",
      );
      expect(windowBg.at(-1)?.[1]).toEqual({ label: "main", value: "#101216" });
      expect(webviewBg.at(-1)?.[1]).toEqual({ label: "main", value: "#101216" });
    });
  });

  it("useRightPane 收起期间窗口连续 resize 零额外重渲染，经 toggle 与 openModule 展开均按最新窗宽钳位", () => {
    setWindowWidth(1400);
    let renderCount = 0;
    let collapsed = false;
    const latest: { current: RightPaneController | null } = { current: null };
    const setSidebarCollapsed = vi.fn((next: boolean) => {
      collapsed = next;
    });

    function Probe({ sidebarCollapsed }: { sidebarCollapsed: boolean }) {
      renderCount += 1;
      latest.current = useRightPane({
        view: "chat",
        platform: "windows",
        moduleIds: ["terminal"],
        sidebarCollapsed,
        setSidebarCollapsed,
      });
      return null;
    }

    const { rerender } = render(<Probe sidebarCollapsed={collapsed} />);
    const rendersBeforeResize = renderCount;

    // 收起态下连续大幅缩放窗口至 880px，不得触发任何顶层重渲染。
    act(() => {
      for (const width of [1280, 1120, 960, 880]) {
        setWindowWidth(width);
        window.dispatchEvent(new Event("resize"));
      }
    });
    expect(renderCount).toBe(rendersBeforeResize);

    // 在 880px 下经 toggle 展开：自动互斥收折左栏，S = 868，钳位至 440px（868 - 420 - 8）。
    act(() => {
      latest.current?.toggle();
    });
    expect(setSidebarCollapsed).toHaveBeenCalledWith(true);
    rerender(<Probe sidebarCollapsed={collapsed} />);
    expect(latest.current?.open).toBe(true);
    expect(latest.current?.renderedSize).toBe(440);

    // 宽屏写入 560px 偏好宽后收起，在收起态缩窄至 900px（仍零重渲染），再经 openModule 展开立即钳位至 460px。
    act(() => {
      setWindowWidth(1400);
      window.dispatchEvent(new Event("resize"));
    });
    act(() => {
      latest.current?.commitSize(560);
      latest.current?.close();
    });
    collapsed = false;
    setSidebarCollapsed.mockClear();
    rerender(<Probe sidebarCollapsed={collapsed} />);
    const rendersWhileClosed = renderCount;

    act(() => {
      setWindowWidth(900);
      window.dispatchEvent(new Event("resize"));
    });
    expect(renderCount).toBe(rendersWhileClosed);

    act(() => {
      latest.current?.openModule("terminal");
    });
    expect(setSidebarCollapsed).toHaveBeenCalledWith(true);
    rerender(<Probe sidebarCollapsed={collapsed} />);
    expect(latest.current?.open).toBe(true);
    expect(latest.current?.renderedSize).toBe(460);
  });
});
