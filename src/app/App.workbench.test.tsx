import { act, fireEvent, render, screen, waitFor, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { afterEach, describe, expect, it, vi } from "vitest";

import { App } from "./App";
import { makeDefaultStatus, resetDesktopTestEnv, setupDesktopMock } from "./tests/desktop-harness.test.helper";

afterEach(() => {
  resetDesktopTestEnv();
});

describe("App 桌面工作台：右侧终端联动与弹窗快捷键收敛", () => {
  const initialInnerWidth = window.innerWidth;

  function setWindowWidth(width: number) {
    Object.defineProperty(window, "innerWidth", { value: width, configurable: true });
  }

  afterEach(() => {
    setWindowWidth(initialInnerWidth);
  });

  it("默认路径注册终端模块但冷启动保持收起、零主动 terminal_create 且不污染 localStorage，展开后接入真终端与顶栏呼吸点", async () => {
    const user = userEvent.setup({ delay: null });
    setWindowWidth(1400);
    const harness = setupDesktopMock({
      platform: "windows",
      apiKeyConfigured: true,
      initialSessions: [
        {
          id: "s-term-1",
          title: "终端联动会话",
          approvalMode: "auto_edit",
          createdAtMs: 1000,
          updatedAtMs: 2000,
          isActive: false,
        },
        {
          id: "s-term-2",
          title: "另一会话",
          approvalMode: "auto_edit",
          createdAtMs: 500,
          updatedAtMs: 1000,
          isActive: false,
        },
      ],
      initialTerminals: [
        {
          terminalId: "term-global-1",
          shellKind: "pwsh",
          cwd: "C:\\repo\\dev-work",
          cwdTrust: "verified",
          cols: 80,
          rows: 24,
          commandState: { kind: "running", commandId: "cmd-1", startedAtMs: 1 },
          alternateScreen: false,
          awaitingInput: false,
        },
      ],
    });
    render(<App />);
    await screen.findByRole("button", { name: "终端联动会话" });

    // 默认路径展示右栏开关，但冷启动右栏收起、未主动调用 terminal_create 且零 localStorage 写入。
    const toggleBtn = screen.getByRole("button", { name: "展开右侧面板" });
    expect(toggleBtn).toBeVisible();
    expect(screen.queryByRole("complementary", { name: "右侧工作面板" })).toBeNull();
    expect(window.localStorage.length).toBe(0);
    expect(harness.invoke.mock.calls.filter(([cmd]) => cmd === "terminal_create")).toHaveLength(0);

    // 运行中的全局用户终端点亮顶栏 6px 呼吸点。
    expect(await within(toggleBtn).findByLabelText("右侧面板有活跃任务")).toBeVisible();

    // 按 Ctrl+J 展开右栏：直接展示已有的全局用户终端而不重复自动创建。
    act(() => {
      window.dispatchEvent(new KeyboardEvent("keydown", { key: "j", ctrlKey: true, bubbles: true }));
    });
    const pane = await screen.findByRole("complementary", { name: "右侧工作面板" });
    expect(pane).toBeVisible();
    expect(within(pane).getByRole("tab", { name: /dev-work/ })).toBeVisible();
    expect(harness.invoke.mock.calls.filter(([cmd]) => cmd === "terminal_create")).toHaveLength(0);

    // 切到另一会话：全局用户终端与顶栏呼吸点保持可见，不被会话切换隐藏。
    await user.click(screen.getByRole("button", { name: "另一会话" }));
    await waitFor(() => {
      expect(within(pane).getByRole("tab", { name: /dev-work/ })).toBeVisible();
      expect(within(toggleBtn).getByLabelText("右侧面板有活跃任务")).toBeVisible();
    });
  });

  it("浏览器预览态展开右栏展示终端空态且零 IPC 调用", async () => {
    const user = userEvent.setup({ delay: null });
    setWindowWidth(1280);
    render(<App />);

    await user.click(screen.getByRole("button", { name: "展开右侧面板" }));
    const pane = await screen.findByRole("complementary", { name: "右侧工作面板" });
    expect(within(pane).getByText("内置终端仅在桌面应用中可用")).toBeVisible();
    expect(within(pane).getByRole("button", { name: "新建终端" })).toBeDisabled();
  });

  it("桌面空视角首次展开自动创建 1 次 User 终端，手动关闭唯一标签停留引导空态且不自动重建", async () => {
    const user = userEvent.setup({ delay: null });
    setWindowWidth(1400);
    const harness = setupDesktopMock({
      platform: "windows",
      apiKeyConfigured: true,
      initialSessions: [
        {
          id: "s-auto-term",
          title: "自动创建终端会话",
          workspaceRoot: "C:\\Users\\demo\\auto-repo",
          approvalMode: "auto_edit",
          createdAtMs: 1000,
          updatedAtMs: 2000,
          isActive: false,
        },
      ],
    });
    render(<App />);
    await screen.findByRole("button", { name: "自动创建终端会话" });

    // 冷启动右栏收起：零 terminal_create。
    expect(harness.invoke.mock.calls.filter(([cmd]) => cmd === "terminal_create")).toHaveLength(0);

    // 首次展开右栏：空视角自动触发 1 次 terminal_create；cwd 与工作区一致时标签去冗余显示 shell 简名，不再渲染冗余底栏。
    await user.click(screen.getByRole("button", { name: "展开右侧面板" }));
    const pane = await screen.findByRole("complementary", { name: "右侧工作面板" });
    const autoTab = await within(pane).findByRole("tab", { name: /pwsh/ });
    expect(autoTab).toBeVisible();
    expect(autoTab).toHaveAttribute("title", expect.stringContaining("auto-repo"));

    const createCalls = harness.invoke.mock.calls.filter(([cmd]) => cmd === "terminal_create");
    expect(createCalls).toHaveLength(1);
    expect(createCalls[0]?.[1]).toEqual({
      input: { cwd: "C:\\Users\\demo\\auto-repo" },
    });

    // 手动关闭唯一终端标签：停留在「暂无打开的终端」引导空态，绝不自动重建。
    await user.click(within(pane).getByRole("button", { name: "关闭终端 pwsh" }));
    expect(await within(pane).findByText("暂无打开的终端")).toBeVisible();
    expect(harness.invoke.mock.calls.filter(([cmd]) => cmd === "terminal_create")).toHaveLength(1);

    // 视口完成有效度量后再次新建终端，应附带估算后的初始 cols/rows 减少起壳尺寸跳变。
    const viewport = pane.lastElementChild;
    expect(viewport).not.toBeNull();
    if (viewport) {
      vi.spyOn(viewport, "getBoundingClientRect").mockReturnValue({
        x: 0,
        y: 0,
        width: 640,
        height: 600,
        top: 0,
        left: 0,
        right: 640,
        bottom: 600,
        toJSON: () => ({}),
      });
      fireEvent(window, new Event("resize"));
    }
    const firstCreateButton = within(pane).getAllByRole("button", { name: "新建终端" })[0];
    expect(firstCreateButton).toBeDefined();
    if (!firstCreateButton) return;
    await user.click(firstCreateButton);
    await waitFor(() => {
      expect(harness.invoke.mock.calls.filter(([cmd]) => cmd === "terminal_create")).toHaveLength(2);
    });
    const secondCreate = harness.invoke.mock.calls.filter(([cmd]) => cmd === "terminal_create")[1];
    expect(secondCreate?.[1]).toEqual({
      input: {
        cwd: "C:\\Users\\demo\\auto-repo",
        cols: 78,
        rows: 29,
      },
    });
  });

  it("键盘从已展开工作区浮层进入设置页时自动收敛浮层，不吞掉设置弹窗的 Escape", async () => {
    const user = userEvent.setup({ delay: null });
    setWindowWidth(1280);
    setupDesktopMock({ platform: "windows", apiKeyConfigured: true });
    render(<App />);
    await screen.findByRole("heading", { level: 1, name: "开始新对话" });

    // 打开工作区浮层后，直接用键盘在侧栏「设置」按 Enter（不触发外部 pointerdown）。
    await user.click(screen.getByRole("button", { name: "绑定会话工作区" }));
    expect(screen.getByRole("dialog", { name: "会话工作区" })).toBeVisible();
    const settingsBtn = screen.getByRole("button", { name: "设置" });
    settingsBtn.focus();
    await user.keyboard("{Enter}");

    // 进入设置页“模型广场”打开「添加服务商」模态框，一次 Escape 必须立刻关闭弹窗。
    await user.click(await screen.findByRole("tab", { name: "模型广场" }));
    await user.click(screen.getByRole("button", { name: "添加服务商" }));
    expect(screen.getByRole("dialog", { name: "添加服务商" })).toBeVisible();
    await user.keyboard("{Escape}");
    expect(screen.queryByRole("dialog", { name: "添加服务商" })).toBeNull();

    // 返回对话页，原工作区浮层已收敛关闭不残留。
    await user.click(screen.getByRole("button", { name: "返回对话" }));
    expect(screen.queryByRole("dialog", { name: "会话工作区" })).toBeNull();
  });

  it("回退确认模态框开启时按 Ctrl+J 不误展开右栏", async () => {
    const user = userEvent.setup({ delay: null });
    const t1 = new Date(2026, 11, 11, 10, 0, 0).getTime();
    setWindowWidth(1280);
    window.history.replaceState(null, "", "/?rightPanePreview=1");
    setupDesktopMock({
      platform: "windows",
      apiKeyConfigured: true,
      initialSessions: [
        {
          id: "s-modal",
          title: "弹窗阻断会话",
          model: "claude-sonnet-4-5",
          approvalMode: "auto_edit",
          createdAtMs: t1,
          updatedAtMs: t1,
          isActive: false,
        },
      ],
      initialMessages: {
        "s-modal": [
          { id: "s-modal:msg:0", role: "user", content: "测试问题", createdAtMs: t1 },
          { id: "s-modal:msg:1", role: "assistant", content: "测试回答", createdAtMs: t1 + 100, status: "completed" },
        ],
      },
    });
    render(<App />);
    await screen.findByText("测试回答");

    await user.click(screen.getByRole("button", { name: "回退到此消息" }));
    expect(await screen.findByRole("dialog", { name: "回退到此消息" })).toBeVisible();

    act(() => {
      window.dispatchEvent(new KeyboardEvent("keydown", { key: "j", ctrlKey: true, bubbles: true }));
    });
    expect(screen.queryByRole("complementary", { name: "右侧工作面板" })).toBeNull();

    await user.click(screen.getByRole("button", { name: "取消" }));
    act(() => {
      window.dispatchEvent(new KeyboardEvent("keydown", { key: "j", ctrlKey: true, bubbles: true }));
    });
    expect(await screen.findByRole("complementary", { name: "右侧工作面板" })).toBeVisible();
  });

  it("空草稿态改默认模型与思考立即套用，有会话时不打断当前选型直至点击新建会话重置", async () => {
    const user = userEvent.setup({ delay: null });
    setWindowWidth(1280);
    const base = makeDefaultStatus("windows", true);
    const firstProfile = base.profiles[0];
    if (!firstProfile) throw new Error("expected default profile");
    const harness = setupDesktopMock({
      platform: "windows",
      apiKeyConfigured: true,
      initialStatus: {
        ...base,
        activeProfileId: firstProfile.id,
        activeModel: "claude-sonnet-4-5",
        reasoningEffort: "high",
        defaultReasoningEffort: "high",
        profiles: [
          {
            ...firstProfile,
            syncedModels: ["claude-sonnet-4-5", "claude-opus-4-1"],
          },
        ],
      },
      initialSessions: [
        {
          id: "s-active",
          title: "进行中会话",
          model: "claude-sonnet-4-5",
          approvalMode: "auto_edit",
          createdAtMs: 1000,
          updatedAtMs: 2000,
          isActive: false,
        },
      ],
      initialMessages: {
        "s-active": [{ id: "m-1", role: "user", content: "继续聊", createdAtMs: 1000 }],
      },
    });
    render(<App />);
    await screen.findByText("继续聊");

    // 1. 当前处于已有会话（activeSessionId !== null）：修改默认模型与默认思考不调用 apply_chat_defaults，保留当前模型
    await user.click(screen.getByRole("button", { name: "设置" }));
    await user.click(await screen.findByRole("tab", { name: "模型广场" }));
    const group = screen.getByRole("group", { name: "默认模型与思考" });
    await user.click(within(within(group).getByRole("radiogroup", { name: "默认模型" })).getByRole("radio", { name: "指定模型" }));
    await user.click(within(group).getByRole("combobox", { name: "指定模型" }));
    await user.click(within(screen.getByRole("listbox", { name: "可选默认模型" })).getByRole("option", { name: "claude-opus-4-1" }));
    await user.click(within(group).getByRole("combobox", { name: "默认思考等级" }));
    await user.click(within(screen.getByRole("listbox")).getByRole("option", { name: "低" }));
    expect(harness.invoke.mock.calls.filter(([cmd]) => cmd === "apply_chat_defaults")).toHaveLength(0);

    await user.click(screen.getByRole("button", { name: "返回对话" }));
    expect(screen.getByRole("button", { name: "模型配置：claude-sonnet-4-5 · 高" })).toBeVisible();

    // 2. 点击「新建会话」触发 apply_chat_defaults，按默认配置重置为 claude-opus-4-1 · 低
    await user.click(screen.getByRole("button", { name: "新建会话" }));
    await waitFor(() => {
      expect(screen.getByRole("button", { name: "模型配置：claude-opus-4-1 · 低" })).toBeVisible();
    });
    const defaultsCallsAfterNew = harness.invoke.mock.calls.filter(([cmd]) => cmd === "apply_chat_defaults").length;
    expect(defaultsCallsAfterNew).toBe(1);

    // 3. 当前处于空草稿态（activeSessionId === null && !isStreaming）：修改默认思考自动调用 apply_chat_defaults 同步刷新空输入舱
    await user.click(screen.getByRole("button", { name: "设置" }));
    await user.click(await screen.findByRole("tab", { name: "模型广场" }));
    await user.click(within(screen.getByRole("group", { name: "默认模型与思考" })).getByRole("combobox", { name: "默认思考等级" }));
    await user.click(within(screen.getByRole("listbox")).getByRole("option", { name: "极高" }));
    await waitFor(() => {
      expect(harness.invoke.mock.calls.filter(([cmd]) => cmd === "apply_chat_defaults").length).toBe(
        defaultsCallsAfterNew + 1,
      );
    });
    await user.click(screen.getByRole("button", { name: "返回对话" }));
    expect(screen.getByRole("button", { name: "模型配置：claude-opus-4-1 · 极高" })).toBeVisible();
  });

  it("外部目录首次信任弹窗加载态防误弹、默焦暂不信任、跨设置页串行一致与已决目录不重复弹窗", async () => {
    const user = userEvent.setup({ delay: null });
    setWindowWidth(1280);
    const harness = setupDesktopMock({
      platform: "windows",
      apiKeyConfigured: true,
      deferSecurityPolicy: true,
    });
    render(<App />);
    await screen.findByRole("heading", { level: 1, name: "开始新对话" });

    // 1. securityPolicy 尚未加载完成（null）时绑定目录，绝不误判为未决并弹出信任确认框。
    harness.dialogPaths.push("C:\\Users\\demo\\loading-dir");
    await user.click(screen.getByRole("button", { name: "绑定会话工作区" }));
    await user.click(screen.getByRole("button", { name: "打开文件夹..." }));
    expect(screen.getByRole("button", { name: "当前工作区：C:\\Users\\demo\\loading-dir" })).toBeVisible();
    expect(screen.queryByRole("dialog", { name: "是否信任此工作区内容？" })).toBeNull();

    // 2. securityPolicy 加载完成后再绑定未决目录：弹出一次 Dialog，默焦「暂不信任」；确认「信任此工作区」后立即切设置改默认模式。
    await act(async () => {
      harness.resolveDeferredSecurityPolicy?.();
      await Promise.resolve();
    });
    harness.dialogPaths.push("C:\\Users\\demo\\ext-repo");
    await user.click(screen.getByRole("button", { name: "当前工作区：C:\\Users\\demo\\loading-dir" }));
    await user.click(screen.getByRole("button", { name: "打开文件夹..." }));

    const trustDialog = await screen.findByRole("dialog", { name: "是否信任此工作区内容？" });
    expect(within(trustDialog).getByRole("button", { name: "暂不信任" })).toHaveFocus();

    harness.deferNextContentTrust = true;
    await user.click(within(trustDialog).getByRole("button", { name: "信任此工作区" }));

    // 完成异步写入后立即切往设置页并修改默认模式，验证不以旧快照覆盖刚写入的 contentTrust。
    await act(async () => {
      harness.resolveDeferredContentTrust?.();
      await Promise.resolve();
    });
    await waitFor(() => {
      expect(screen.queryByRole("dialog", { name: "是否信任此工作区内容？" })).toBeNull();
    });

    await user.click(screen.getByRole("button", { name: "设置" }));
    await user.click(await screen.findByRole("tab", { name: "安全与权限" }));
    const modeGroup = screen.getByRole("radiogroup", { name: "新会话默认权限模式" });
    await user.click(within(modeGroup).getByRole("radio", { name: "仅查看" }));

    const trustRegion = await screen.findByRole("region", { name: "C:\\Users\\demo\\ext-repo" });
    expect(within(trustRegion).getByText("已信任")).toBeVisible();
    expect(within(modeGroup).getByRole("radio", { name: "仅查看" })).toHaveAttribute(
      "aria-checked",
      "true",
    );

    // 3. 返回对话后新建会话并再次选择同一目录（含大小写/斜杠等价路径），绝不重复弹窗。
    await user.click(screen.getByRole("button", { name: "返回对话" }));
    await user.click(screen.getByRole("button", { name: "新建会话" }));
    harness.dialogPaths.push("c:/users/demo/ext-repo/");
    await user.click(screen.getByRole("button", { name: "绑定会话工作区" }));
    await user.click(screen.getByRole("button", { name: "打开文件夹..." }));
    expect(screen.getByRole("button", { name: "当前工作区：c:/users/demo/ext-repo/" })).toBeVisible();
    expect(screen.queryByRole("dialog", { name: "是否信任此工作区内容？" })).toBeNull();

    // 4. 在工作区胶囊切换信任并挂起写入，立即切设置页修改默认模式：验证串行排队不互相覆盖。
    const savesBeforeToggle = harness.savePolicyInputs.length;
    await user.click(screen.getByRole("button", { name: "当前工作区：c:/users/demo/ext-repo/" }));
    harness.deferNextContentTrust = true;
    await user.click(screen.getByRole("switch", { name: "信任工作区内容：ext-repo" }));
    await user.click(screen.getByRole("button", { name: "设置" }));
    await user.click(await screen.findByRole("tab", { name: "安全与权限" }));
    await user.click(
      within(screen.getByRole("radiogroup", { name: "新会话默认权限模式" })).getByRole("radio", {
        name: "完全自主",
      }),
    );
    expect(harness.savePolicyInputs).toHaveLength(savesBeforeToggle);

    await act(async () => {
      harness.resolveDeferredContentTrust?.();
      await Promise.resolve();
    });
    await waitFor(() => {
      expect(harness.savePolicyInputs).toHaveLength(savesBeforeToggle + 1);
    });
    const normalizedRegion = await screen.findByRole("region", { name: "c:/users/demo/ext-repo/" });
    expect(within(normalizedRegion).getByText("暂不信任")).toBeVisible();
  });
});
