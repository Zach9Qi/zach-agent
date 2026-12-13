import { act, render, screen, waitFor, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { afterEach, describe, expect, it } from "vitest";

import { THEME_STORAGE_KEY } from "@/lib/theme";

import { App } from "./App";
import {
  makeDefaultStatus,
  makeDefaultTerminalShells,
  pasteInto,
  resetDesktopTestEnv,
  setupDesktopMock,
} from "./tests/desktop-harness.test.helper";

afterEach(() => {
  resetDesktopTestEnv();
});

describe("App 桌面工作台：独立设置页、服务商同步与模型连通测试", () => {
  it("独立设置页隐藏对话侧栏、支持多 Tab 与主题切换、钥匙串配置且 localStorage 零密钥", async () => {
    const user = userEvent.setup({ delay: null });
    setupDesktopMock({ platform: "windows", apiKeyConfigured: false });
    render(<App />);

    await screen.findByRole("heading", { level: 1, name: "尚未配置 API 密钥" });
    expect(screen.getByRole("button", { name: "最小化" })).toBeInTheDocument();

    // 从缺密钥空态点击“前往设置”直接进入独立设置全页并落到“模型广场”Tab，聊天侧栏隐藏。
    await user.click(screen.getByRole("button", { name: "前往设置" }));
    expect(await screen.findByRole("heading", { level: 1, name: "模型广场" })).toBeInTheDocument();
    expect(screen.queryByRole("navigation", { name: "侧栏" })).not.toBeInTheDocument();
    expect(screen.getByRole("navigation", { name: "设置导航" })).toBeInTheDocument();
    expect(screen.getByRole("button", { name: "最小化" })).toBeInTheDocument();

    // 切到“关于”Tab 检查桌面运行时信息，再切到“通用”Tab 用主题预览卡切深色主题。
    await user.click(screen.getByRole("tab", { name: "关于" }));
    expect(await screen.findByText("agent-core 0.1.0")).toBeVisible();

    await user.click(screen.getByRole("tab", { name: "通用" }));
    const themeGroup = screen.getByRole("radiogroup", { name: "主题外观" });
    await user.click(within(themeGroup).getByRole("radio", { name: "深色" }));
    expect(document.documentElement.dataset.theme).toBe("dark");
    expect(window.localStorage.getItem(THEME_STORAGE_KEY)).toBe("dark");

    // 切回“模型广场”保存默认配置密钥后关闭弹窗，且校验 localStorage 零密钥。
    await user.click(screen.getByRole("tab", { name: "模型广场" }));
    expect(screen.getByText("未配密钥")).toBeInTheDocument();
    await user.click(screen.getByRole("button", { name: "编辑 Anthropic 默认" }));
    const editDialog = screen.getByRole("dialog", { name: "编辑服务商：Anthropic 默认" });
    await pasteInto(within(editDialog).getByLabelText("API 密钥"), "sk-ant-super-secret-value");
    await user.click(within(editDialog).getByRole("button", { name: "保存配置" }));

    await waitFor(() => {
      expect(screen.queryByRole("dialog")).toBeNull();
    });
    expect(screen.queryByText("未配密钥")).toBeNull();
    for (let i = 0; i < window.localStorage.length; i += 1) {
      const k = window.localStorage.key(i) ?? "";
      const v = window.localStorage.getItem(k) ?? "";
      expect(k).toBe(THEME_STORAGE_KEY);
      expect(v).not.toContain("sk-ant");
    }
  });

  it("支持同协议多配置新增、/v1/models 同步、持久化安全策略保存与输入舱 ModelSwitcher 跨配置切换", async () => {
    const user = userEvent.setup({ delay: null });
    const harness = setupDesktopMock({
      platform: "windows",
      apiKeyConfigured: true,
    });
    harness.syncModelsResult = ["claude-sonnet-4-5", "claude-opus-4-1"];
    render(<App />);

    await screen.findByRole("heading", { level: 1, name: "开始新对话" });

    // 从输入舱 ModelSwitcher 顶栏图标入口直达独立设置页“模型广场”Tab。
    await user.click(screen.getByRole("button", { name: "模型配置：claude-sonnet-4-5" }));
    await user.click(screen.getByRole("button", { name: "前往模型广场" }));
    await screen.findByRole("heading", { level: 1, name: "模型广场" });

    // 新增同协议第二个 Anthropic 中转配置（自定义），并先加自定义模型再同步。
    await user.click(screen.getByRole("button", { name: "添加服务商" }));
    await user.click(screen.getByRole("combobox", { name: "服务商" }));
    await user.click(within(screen.getByRole("listbox")).getByRole("option", { name: "自定义" }));
    await pasteInto(screen.getByLabelText("配置名称"), "Anthropic 中转");
    const urlInput = screen.getByLabelText("Base URL");
    await user.clear(urlInput);
    await pasteInto(urlInput, "https://relay.example.com");
    await pasteInto(screen.getByLabelText("API 密钥"), "sk-ant-relay-key");
    await pasteInto(screen.getByLabelText("手动添加模型"), "claude-custom-fast");
    await user.click(screen.getByRole("button", { name: "添加" }));
    await user.click(screen.getByRole("button", { name: "同步模型" }));

    await waitFor(() => {
      expect(harness.syncModelsInputs).toHaveLength(1);
    });
    await user.click(screen.getByRole("button", { name: "保存配置" }));
    await waitFor(() => {
      expect(harness.saveProfileInputs).toHaveLength(1);
    });
    expect(harness.saveProfileInputs[0]).toMatchObject({
      name: "Anthropic 中转",
      preset: "custom",
      custom: {
        protocol: "anthropic_messages",
        baseUrl: "https://relay.example.com",
        authMode: "api_key",
      },
      syncedModels: ["claude-sonnet-4-5", "claude-opus-4-1"],
      customModels: ["claude-custom-fast"],
    });

    // 通过设置搜索跨 Tab 定位并修改新会话默认权限模式（即时自动保存，无需再点保存按钮）。
    await pasteInto(screen.getByRole("searchbox", { name: "搜索设置" }), "默认权限模式");
    const modeGroup = screen.getByRole("radiogroup", { name: "新会话默认权限模式" });
    await user.click(within(modeGroup).getByRole("radio", { name: "仅查看" }));
    await waitFor(() => {
      expect(harness.savePolicyInputs).toHaveLength(1);
    });
    expect(harness.savePolicyInputs[0]?.defaultMode).toBe("read_only");

    // 返回对话并在 ModelSwitcher 切换到新配置同步出来的 claude-opus-4-1 模型。
    await user.click(screen.getByRole("button", { name: "返回对话" }));
    expect(screen.getByRole("button", { name: "模型配置：claude-custom-fast" })).toBeInTheDocument();
    await user.click(screen.getByRole("button", { name: "模型配置：claude-custom-fast" }));
    const switcher = screen.getByRole("dialog", { name: "切换模型" });
    await user.click(within(switcher).getByRole("button", { name: "claude-opus-4-1" }));
    await waitFor(() => {
      expect(harness.setActiveModelInputs).toHaveLength(1);
    });
    expect(harness.setActiveModelInputs[0]?.model).toBe("claude-opus-4-1");
    expect(screen.getByRole("button", { name: "模型配置：claude-opus-4-1" })).toBeInTheDocument();
  });

  it("macOS 独立设置页隐藏窗口三键并保留顶部拖拽区", async () => {
    const user = userEvent.setup({ delay: null });
    setupDesktopMock({ platform: "macos", apiKeyConfigured: true });
    render(<App />);

    await screen.findByRole("heading", { level: 1, name: "开始新对话" });
    await user.click(screen.getByRole("button", { name: "设置" }));

    await screen.findByRole("navigation", { name: "设置导航" });
    const dragHeader = screen
      .getAllByRole("banner")
      .find((node) => node.hasAttribute("data-tauri-drag-region"));
    expect(dragHeader).toBeDefined();
    expect(screen.queryByRole("button", { name: "最小化" })).not.toBeInTheDocument();
    expect(screen.queryByRole("button", { name: "最大化" })).not.toBeInTheDocument();
    expect(screen.queryByRole("button", { name: "关闭" })).not.toBeInTheDocument();
  });

  it("Windows 桌面端在聊天页与设置页之间往返切换时顶栏最大化/还原状态保持同步且不重复查询", async () => {
    const user = userEvent.setup({ delay: null });
    const harness = setupDesktopMock({ platform: "windows", apiKeyConfigured: true });
    render(<App />);

    await screen.findByRole("heading", { level: 1, name: "开始新对话" });
    await user.click(screen.getByRole("button", { name: "最大化" }));
    expect(await screen.findByRole("button", { name: "还原" })).toBeInTheDocument();

    const queryCountBeforeSettings = harness.invoke.mock.calls.filter(
      ([cmd]) => cmd === "plugin:window|is_maximized",
    ).length;

    // 切入设置页：直接继承顶层受控最大化态，不触发子 TitleBar 二次查询。
    await user.click(screen.getByRole("button", { name: "设置" }));
    await screen.findByRole("navigation", { name: "设置导航" });
    const settingsRestoreBtn = screen.getByRole("button", { name: "还原" });
    expect(
      harness.invoke.mock.calls.filter(([cmd]) => cmd === "plugin:window|is_maximized").length,
    ).toBe(queryCountBeforeSettings);

    // 在设置页点击“还原”并返回聊天页，顶栏应同步回落为“最大化”。
    await user.click(settingsRestoreBtn);
    expect(await screen.findByRole("button", { name: "最大化" })).toBeInTheDocument();

    await user.click(screen.getByRole("button", { name: "返回对话" }));
    await screen.findByRole("heading", { level: 1, name: "开始新对话" });
    expect(screen.getByRole("button", { name: "最大化" })).toBeInTheDocument();
  });

  it("App 端到端串联 ModelSwitcher 推理强度写入与设置页单轮最大步数保存", async () => {
    const user = userEvent.setup({ delay: null });
    const harness = setupDesktopMock({ platform: "windows", apiKeyConfigured: true });
    render(<App />);

    await screen.findByRole("heading", { level: 1, name: "开始新对话" });

    // 输入舱 ModelSwitcher 打开全局「思考」开关并选择“极高”，验证调用 set_reasoning_effort 与触发按钮更新。
    await user.click(screen.getByRole("button", { name: "模型配置：claude-sonnet-4-5" }));
    const switcher = screen.getByRole("dialog", { name: "切换模型" });
    await user.click(within(switcher).getByRole("switch", { name: "思考" }));
    await waitFor(() => {
      expect(harness.setEffortInputs).toEqual([{ effort: "medium" }]);
    });
    await user.click(within(switcher).getByRole("radio", { name: "极高" }));
    await waitFor(() => {
      expect(harness.setEffortInputs).toEqual([{ effort: "medium" }, { effort: "xhigh" }]);
    });
    expect(
      screen.getByRole("button", { name: "模型配置：claude-sonnet-4-5 · 极高" }),
    ).toBeInTheDocument();
    await user.click(within(switcher).getByRole("button", { name: "收藏 claude-sonnet-4-5" }));
    await waitFor(() => {
      expect(harness.setFavoriteInputs).toEqual([
        { profileId: "anthropic-default", model: "claude-sonnet-4-5", favorite: true },
      ]);
    });

    // 关闭模型面板并实际发送消息：后端记录最近使用且前端同步刷新最近使用标签。
    await user.keyboard("{Escape}");
    await pasteInto(screen.getByLabelText("输入消息"), "验证最近使用记录");
    await user.click(screen.getByRole("button", { name: "发送" }));
    await user.click(screen.getByRole("button", { name: "模型配置：claude-sonnet-4-5 · 极高" }));
    const switcherAfterSend = screen.getByRole("dialog", { name: "切换模型" });
    await waitFor(() => {
      expect(
        within(switcherAfterSend).getByRole("button", { name: /最近使用.*1个/ }),
      ).toBeInTheDocument();
    });
    await user.keyboard("{Escape}");

    // 进入设置页“通用”关闭“不限”开关并保存 40 步，验证调用 set_max_steps；
    // 同时验证冷启动与打开设置页各拉取一次 get_terminal_shells，切换 shell 后直接以返回值更新状态不再额外请求。
    await user.click(screen.getByRole("button", { name: "设置" }));
    const unlimitedSwitch = await screen.findByRole("switch", { name: "不限" });
    await user.click(unlimitedSwitch);
    await pasteInto(screen.getByLabelText("单轮步数上限"), "40");
    await user.click(screen.getByRole("button", { name: "保存" }));
    await waitFor(() => {
      expect(harness.setMaxStepsInputs).toEqual([{ maxSteps: 40 }]);
    });

    const shellTrigger = screen.getByRole("combobox", { name: "终端 shell" });
    await waitFor(() => {
      expect(shellTrigger).toHaveTextContent("自动（PowerShell 7）");
    });
    expect(
      harness.invoke.mock.calls.filter(([cmd]) => cmd === "get_terminal_shells"),
    ).toHaveLength(2);
    await user.click(shellTrigger);
    await user.click(
      within(screen.getByRole("listbox")).getByRole("option", { name: "Windows PowerShell 5.1" }),
    );
    await waitFor(() => {
      expect(harness.setTerminalShellInputs).toEqual([{ shell: "windowsPowerShell" }]);
    });
    expect(shellTrigger).toHaveTextContent("Windows PowerShell 5.1");
    expect(
      harness.invoke.mock.calls.filter(([cmd]) => cmd === "get_terminal_shells"),
    ).toHaveLength(2);
  });

  it("设置页保存有效 API 密钥后经 onApiKeyReady 自动清除空白新会话与已有会话的 MISSING_API_KEY 报错且不误清其他错误", async () => {
    const user = userEvent.setup({ delay: null });
    const harness = setupDesktopMock({
      apiKeyConfigured: false,
      initialSessions: [
        { id: "s-1", title: "缺密钥会话", approvalMode: "auto_edit", createdAtMs: 2000, updatedAtMs: 2000, isActive: false },
        { id: "s-2", title: "工作区报错会话", approvalMode: "auto_edit", createdAtMs: 1000, updatedAtMs: 1000, isActive: false },
      ],
      initialMessages: {
        "s-1": [{ id: "m-1", role: "user", content: "旧提问一", createdAtMs: 2000 }],
        "s-2": [{ id: "m-2", role: "user", content: "旧提问二", createdAtMs: 1000 }],
      },
    });
    render(<App />);

    await screen.findByText("旧提问一");

    // 1. 已有会话 s-1 触发 MISSING_API_KEY。
    harness.failNextSend = {
      code: "MISSING_API_KEY",
      message: "请先在设置中配置密钥",
      retryable: false,
    };
    await pasteInto(screen.getByLabelText("输入消息"), "s1 尝试发送");
    await user.click(screen.getByRole("button", { name: "发送" }));
    expect(await screen.findByRole("alert")).toHaveTextContent("尚未配置 API 密钥");

    // 2. 已有会话 s-2 触发 INVALID_WORKSPACE（不应被后续保存密钥误清）。
    await user.click(screen.getByRole("button", { name: "工作区报错会话" }));
    await screen.findByText("旧提问二");
    harness.failNextSend = {
      code: "INVALID_WORKSPACE",
      message: "绑定目录已删除",
      retryable: false,
    };
    await pasteInto(screen.getByLabelText("输入消息"), "s2 尝试发送");
    await user.click(screen.getByRole("button", { name: "发送" }));
    expect(await screen.findByRole("alert")).toHaveTextContent("工作区路径不可用");

    // 3. 新建空白会话触发 newSessionError = MISSING_API_KEY。
    await user.click(screen.getByRole("button", { name: "新建会话" }));
    harness.failNextSend = {
      code: "MISSING_API_KEY",
      message: "新会话未配置密钥",
      retryable: false,
    };
    await pasteInto(screen.getByLabelText("输入消息"), "新会话尝试发送");
    await user.click(screen.getByRole("button", { name: "发送" }));
    expect(await screen.findByRole("alert")).toHaveTextContent("尚未配置 API 密钥");

    // 4. 前往设置页走完整 saveProviderProfile 链路保存新密钥后返回对话。
    await user.click(screen.getByRole("button", { name: "设置" }));
    await user.click(screen.getByRole("tab", { name: "模型广场" }));
    await user.click(screen.getByRole("button", { name: "编辑 Anthropic 默认" }));
    const dialog = screen.getByRole("dialog", { name: "编辑服务商：Anthropic 默认" });
    await pasteInto(within(dialog).getByLabelText("API 密钥"), "sk-ant-valid-123");
    await user.click(within(dialog).getByRole("button", { name: "保存配置" }));
    expect(await screen.findByText("配置已保存，已同步 2 个模型")).toBeVisible();

    await user.click(screen.getByRole("button", { name: "返回对话" }));
    expect(screen.queryByRole("alert")).toBeNull();

    // s-1 的 MISSING_API_KEY 已被清除。
    await user.click(screen.getByRole("button", { name: "缺密钥会话" }));
    await screen.findByText("旧提问一");
    expect(screen.queryByRole("alert")).toBeNull();

    // s-2 的 INVALID_WORKSPACE 必须完整保留。
    await user.click(screen.getByRole("button", { name: "工作区报错会话" }));
    await screen.findByText("旧提问二");
    expect(screen.getByRole("alert")).toHaveTextContent("工作区路径不可用：绑定目录已删除");
  });

  it("保存后自动同步乱序防护：后发胜出时先发失败与卸载设置页后的迟到刷新均不回写", async () => {
    const user = userEvent.setup({ delay: null });
    const harness = setupDesktopMock({ platform: "windows", apiKeyConfigured: true });
    harness.deferRefresh = true;
    render(<App />);

    await screen.findByRole("heading", { level: 1, name: "开始新对话" });
    await user.click(screen.getByRole("button", { name: "设置" }));
    await user.click(screen.getByRole("tab", { name: "模型广场" }));

    // 路径 (a)：同一配置两次保存触发 A/B -> 先 resolve B、再 reject A -> 反馈保持 B 且无 alert。
    await user.click(screen.getByRole("button", { name: "编辑 Anthropic 默认" }));
    let dialog = screen.getByRole("dialog", { name: "编辑服务商：Anthropic 默认" });
    await pasteInto(within(dialog).getByLabelText("API 密钥"), "sk-ant-key-A", user);
    await user.click(within(dialog).getByRole("button", { name: "保存配置" }));
    expect(await screen.findByText("配置已保存，正在同步模型…")).toBeVisible();

    await user.click(screen.getByRole("button", { name: "编辑 Anthropic 默认" }));
    dialog = screen.getByRole("dialog", { name: "编辑服务商：Anthropic 默认" });
    await pasteInto(within(dialog).getByLabelText("API 密钥"), "sk-ant-key-B", user);
    await user.click(within(dialog).getByRole("button", { name: "保存配置" }));
    expect(harness.deferredRefreshes).toHaveLength(2);

    const [refreshA, refreshB] = harness.deferredRefreshes;
    await act(async () => {
      refreshB?.resolve(["claude-b-1", "claude-b-2"]);
    });
    expect(await screen.findByRole("status")).toHaveTextContent("配置已保存，已同步 2 个模型");

    await act(async () => {
      refreshA?.reject({ code: "PROVIDER_ERROR", message: "先发 A 超时", retryable: true });
    });
    expect(screen.getByRole("status")).toHaveTextContent("配置已保存，已同步 2 个模型");
    expect(screen.queryByRole("alert")).toBeNull();

    // 路径 (b)：返回对话卸载设置页后，迟到刷新 C 仍被序号拦截不覆写 ModelSwitcher。
    await user.click(screen.getByRole("button", { name: "编辑 Anthropic 默认" }));
    dialog = screen.getByRole("dialog", { name: "编辑服务商：Anthropic 默认" });
    await pasteInto(within(dialog).getByLabelText("API 密钥"), "sk-ant-key-C", user);
    await user.click(within(dialog).getByRole("button", { name: "保存配置" }));

    await user.click(screen.getByRole("button", { name: "编辑 Anthropic 默认" }));
    dialog = screen.getByRole("dialog", { name: "编辑服务商：Anthropic 默认" });
    await pasteInto(within(dialog).getByLabelText("API 密钥"), "sk-ant-key-D", user);
    await user.click(within(dialog).getByRole("button", { name: "保存配置" }));
    const refreshC = harness.deferredRefreshes[2];
    const refreshD = harness.deferredRefreshes[3];

    await act(async () => {
      refreshD?.resolve(["claude-d-latest", "claude-d-mini"]);
    });
    await user.click(screen.getByRole("button", { name: "返回对话" }));
    await screen.findByRole("heading", { level: 1, name: "开始新对话" });

    await act(async () => {
      refreshC?.resolve(["claude-c-stale-overwrite"]);
    });

    await user.click(screen.getByRole("button", { name: /模型配置：/ }));
    const switcher = screen.getByRole("dialog", { name: "切换模型" });
    expect(within(switcher).getByText("claude-d-latest")).toBeVisible();
    expect(within(switcher).queryByText("claude-c-stale-overwrite")).toBeNull();
  });

  it("保存后自动同步乱序防护：刷新进行中仅改名保存递增序号，迟到刷新不回写旧名称", async () => {
    const user = userEvent.setup({ delay: null });
    const harness = setupDesktopMock({ platform: "windows", apiKeyConfigured: true });
    harness.deferRefresh = true;
    render(<App />);

    await screen.findByRole("heading", { level: 1, name: "开始新对话" });
    await user.click(screen.getByRole("button", { name: "设置" }));
    await user.click(screen.getByRole("tab", { name: "模型广场" }));

    await user.click(screen.getByRole("button", { name: "编辑 Anthropic 默认" }));
    let dialog = screen.getByRole("dialog", { name: "编辑服务商：Anthropic 默认" });
    await pasteInto(within(dialog).getByLabelText("API 密钥"), "sk-ant-key-E", user);
    await user.click(within(dialog).getByRole("button", { name: "保存配置" }));
    expect(harness.deferredRefreshes).toHaveLength(1);
    const refreshE = harness.deferredRefreshes[0];

    await user.click(screen.getByRole("button", { name: "编辑 Anthropic 默认" }));
    dialog = screen.getByRole("dialog", { name: "编辑服务商：Anthropic 默认" });
    const nameInput = within(dialog).getByLabelText("配置名称");
    await user.clear(nameInput);
    await pasteInto(nameInput, "Anthropic 改名后", user);
    await user.click(within(dialog).getByRole("button", { name: "保存配置" }));
    expect(harness.deferredRefreshes).toHaveLength(1);
    expect(screen.getByRole("article", { name: "Anthropic 改名后" })).toBeVisible();

    await act(async () => {
      refreshE?.resolve(["claude-e-stale"], "Anthropic 默认");
    });
    expect(screen.getByRole("article", { name: "Anthropic 改名后" })).toBeVisible();
    expect(screen.getByRole("status")).toHaveTextContent("配置已保存");
  });

  it("刷新进行中删除同一配置递增序号：迟到的在途刷新失败或返回均不弹窗报错也不复活已删配置", async () => {
    const user = userEvent.setup({ delay: null });
    const harness = setupDesktopMock({ platform: "windows", apiKeyConfigured: true });
    harness.deferRefresh = true;
    render(<App />);

    await screen.findByRole("heading", { level: 1, name: "开始新对话" });
    await user.click(screen.getByRole("button", { name: "设置" }));
    await user.click(screen.getByRole("tab", { name: "模型广场" }));

    // 1. 触发在途 refresh_provider_models（deferred）。
    await user.click(screen.getByRole("button", { name: "编辑 Anthropic 默认" }));
    const editDialog = screen.getByRole("dialog", { name: "编辑服务商：Anthropic 默认" });
    await pasteInto(within(editDialog).getByLabelText("API 密钥"), "sk-ant-before-delete");
    await user.click(within(editDialog).getByRole("button", { name: "保存配置" }));
    expect(await screen.findByText("配置已保存，正在同步模型…")).toBeVisible();
    expect(harness.deferredRefreshes).toHaveLength(1);
    const inFlightRefresh = harness.deferredRefreshes[0];

    // 2. 在刷新挂起期间删除并确认删除该配置（handleDeleteProfile 递增该配置序号）。
    await user.click(screen.getByRole("button", { name: "删除 Anthropic 默认" }));
    const confirmDialog = screen.getByRole("dialog", { name: "删除服务商" });
    await user.click(within(confirmDialog).getByRole("button", { name: "确认删除" }));
    expect(await screen.findByRole("status")).toHaveTextContent("已删除服务商并清除密钥");
    expect(screen.queryByRole("button", { name: "编辑 Anthropic 默认" })).toBeNull();

    // 3. 迟到在途刷新因后端检测到已删而 reject，须被序号守卫忽略，页面无 role=alert 且配置不复活。
    await act(async () => {
      inFlightRefresh?.reject({
        code: "INVALID_INPUT",
        message: "连接配置在同步期间已变更，请重试",
        retryable: false,
      });
    });
    expect(screen.queryByRole("alert")).toBeNull();
    expect(screen.getByRole("status")).toHaveTextContent("已删除服务商并清除密钥");
    expect(screen.queryByRole("button", { name: "编辑 Anthropic 默认" })).toBeNull();
  });

  it("App 端到端串联独立模型测试区的批量/单模型连通测试与单处报错", async () => {
    const user = userEvent.setup({ delay: null });
    const harness = setupDesktopMock({ platform: "windows", apiKeyConfigured: true });
    harness.testModelLatencyMs = 186;
    render(<App />);

    await screen.findByRole("heading", { level: 1, name: "开始新对话" });
    await user.click(screen.getByRole("button", { name: "设置" }));
    await user.click(screen.getByRole("tab", { name: "模型广场" }));

    // 服务商卡片不再展开；在独立「模型测试」区勾选并批量测试。
    expect(screen.queryByRole("button", { name: /展开 .* 模型列表/ })).toBeNull();
    const testRegion = screen.getByRole("region", { name: "模型测试" });
    await user.click(
      within(testRegion).getByRole("checkbox", {
        name: "选择 Anthropic 默认 的 claude-sonnet-4-5",
      }),
    );
    await user.click(within(testRegion).getByRole("button", { name: "批量测试 (1)" }));
    expect(await within(testRegion).findByText("已连通 · 186ms")).toBeVisible();
    expect(harness.testModelInputs).toEqual([
      {
        profileId: "anthropic-default",
        preset: "anthropic",
        model: "claude-sonnet-4-5",
      },
    ]);

    // 复测失败仅在行下 role=alert 单处显示，不重复显示“连接失败”。
    harness.failNextTestModel = {
      code: "PROVIDER_ERROR",
      message: "上游模型返回 401 未授权",
      retryable: false,
    };
    await user.click(
      within(testRegion).getByRole("button", {
        name: /重新测试 Anthropic 默认 模型 claude-sonnet-4-5 连通性/,
      }),
    );
    expect(await within(testRegion).findByRole("alert")).toHaveTextContent("上游模型返回 401 未授权");
    expect(within(testRegion).queryByText("连接失败")).toBeNull();
    expect(screen.getAllByText(/上游模型返回 401 未授权/)).toHaveLength(1);
  });

  it("零服务商冷启动展示空态与未配置模型，点击前往设置直达模型广场并可快速接入预设", async () => {
    const user = userEvent.setup({ delay: null });
    setupDesktopMock({
      platform: "windows",
      initialStatus: {
        ...makeDefaultStatus("windows", false),
        activeProfileId: null,
        activeModel: null,
        profiles: [],
      },
    });
    render(<App />);

    expect(await screen.findByRole("heading", { level: 1, name: "尚未配置模型连接" })).toBeVisible();
    expect(screen.getByText("添加一个模型服务商即可开始对话")).toBeVisible();
    const switcher = screen.getByRole("button", { name: "模型配置：未配置模型" });
    expect(switcher).toBeVisible();

    await user.click(switcher);
    const switcherDialog = screen.getByRole("dialog", { name: "切换模型" });
    expect(within(switcherDialog).getByText("尚未添加服务商，请前往模型广场配置。")).toBeVisible();
    await user.click(within(switcherDialog).getByRole("button", { name: "关闭模型切换面板" }));

    await user.click(screen.getByRole("button", { name: "前往设置" }));
    expect(await screen.findByRole("heading", { level: 1, name: "模型广场" })).toBeVisible();
    expect(document.querySelectorAll("[data-provider-card]")).toHaveLength(0);

    const quickGrid = screen.getByLabelText("快速接入服务商");
    expect(quickGrid).toBeVisible();
    await user.click(within(quickGrid).getByRole("button", { name: "DeepSeek" }));

    const addDialog = screen.getByRole("dialog", { name: "添加服务商" });
    expect(addDialog).toBeVisible();
    expect(within(addDialog).getByLabelText("配置名称")).toHaveValue("DeepSeek");
    expect(within(addDialog).getByLabelText("API 密钥")).toHaveValue("");
    await user.click(within(addDialog).getByRole("button", { name: "关闭对话框" }));
    expect(screen.queryByRole("dialog", { name: "添加服务商" })).toBeNull();
  });

  it("在已有会话中进入设置修改压缩参数后返回对话，触发 get_session_detail 静默刷新上下文状态", async () => {
    const user = userEvent.setup({ delay: null });
    const harness = setupDesktopMock({
      platform: "windows",
      apiKeyConfigured: true,
      initialSessions: [
        {
          id: "s-ctx",
          title: "上下文会话",
          model: "claude-sonnet-4-5",
          approvalMode: "auto_edit",
          createdAtMs: 1_000,
          updatedAtMs: 2_000,
          isActive: false,
        },
      ],
      initialMessages: {
        "s-ctx": [
          { id: "u-1", role: "user", content: "测试问题", createdAtMs: 1_000 },
          { id: "a-1", role: "assistant", content: "测试回答", createdAtMs: 1_500 },
        ],
      },
      initialContextStatus: {
        "s-ctx": {
          usedTokens: 40_000,
          breakdown: {
            systemTokens: 2_000,
            toolsTokens: 8_000,
            summaryTokens: 0,
            conversationTokens: 20_000,
            toolIoTokens: 10_000,
            mediaTokens: 0,
          },
          windowTokens: 100_000,
          windowTokensKnown: true,
          inputBudgetTokens: 90_000,
          autoCompactThresholdTokens: 76_500,
          usageSource: "exact",
          compactionRecommended: false,
          appliedMicroPrune: false,
          appliedHardTruncate: false,
        },
      },
    });
    render(<App />);

    await screen.findByText("测试回答");
    const detailCallsBefore = harness.invoke.mock.calls.filter(
      ([cmd]) => cmd === "get_session_detail",
    ).length;

    await user.click(screen.getByRole("button", { name: "设置" }));
    const thresholdField = await screen.findByLabelText("自动压缩触发阈值");
    await user.clear(thresholdField);
    await pasteInto(thresholdField, "70");
    await user.click(screen.getByRole("button", { name: "保存阈值" }));
    expect(await screen.findByText("已保存为 70%")).toBeVisible();

    await user.click(screen.getByRole("button", { name: "返回对话" }));
    await waitFor(() => {
      const detailCallsAfter = harness.invoke.mock.calls.filter(
        ([cmd]) => cmd === "get_session_detail",
      ).length;
      expect(detailCallsAfter).toBe(detailCallsBefore + 1);
    });
    expect(await screen.findByRole("button", { name: /上下文\s*40%/ })).toBeInTheDocument();
  });

  it("Windows 配置 Git Bash 时冷启动即让对话内联终端以 POSIX 语法渲染统一短目录提示符，且设置页切换 shell 后实时同步", async () => {
    const user = userEvent.setup({ delay: null });
    const baseShells = makeDefaultTerminalShells("windows");
    const gitBashOption = baseShells.options.find((option) => option.id === "gitBash") ?? null;
    setupDesktopMock({
      platform: "windows",
      apiKeyConfigured: true,
      initialTerminalShells: {
        ...baseShells,
        selected: "gitBash",
        effective: gitBashOption,
      },
      initialSessions: [
        {
          id: "s-shell",
          title: "Git Bash 验证",
          workspaceRoot: "C:\\Users\\demo\\zach-agent",
          approvalMode: "auto_edit",
          createdAtMs: 1_000,
          updatedAtMs: 2_000,
          isActive: false,
        },
      ],
      initialMessages: {
        "s-shell": [
          { id: "u-1", role: "user", content: "统计源码行数", createdAtMs: 1_000 },
          {
            id: "a-1",
            role: "assistant",
            content: "统计完成",
            status: "completed",
            createdAtMs: 2_000,
            steps: [
              {
                id: "run-1:step:0",
                stepIndex: 0,
                status: "completed",
                durationMs: 600,
                toolCalls: [
                  {
                    toolUseId: "tu-exec-1",
                    toolName: "exec",
                    arguments: { command: "find src -name '*.ts' | wc -l" },
                    output: { content: [{ type: "text", text: "exit 0\n42\n" }], isError: false },
                    durationMs: 600,
                    status: "completed",
                  },
                ],
              },
              {
                id: "run-1:step:1",
                stepIndex: 1,
                status: "completed",
                text: "统计完成",
                toolCalls: [],
              },
            ],
          },
        ],
      },
    });
    render(<App />);

    await screen.findByText("统计完成");
    await user.click(screen.getByRole("button", { name: /已完成 2 步/ }));
    await user.click(screen.getByRole("button", { name: /^运行 find src -name '\*\.ts' \| wc -l/ }));

    const detail = screen.getByRole("region", { name: /运行 find src .* 的详情/ });
    await waitFor(() => {
      expect(detail.querySelector("[data-inline-terminal-prompt]")?.textContent).toBe("➜ zach-agent");
      expect(detail.querySelector("[data-inline-terminal-prompt]")?.getAttribute("data-prompt-syntax")).toBe("posix");
      expect(detail.querySelector("[data-inline-terminal-cmd]")?.getAttribute("data-cmd-syntax")).toBe("posix");
    });

    // 进入设置页切换为 Windows PowerShell 5.1 并返回对话，内嵌终端语法同步切回 powerShell，目录提示符保持统一形态。
    await user.click(screen.getByRole("button", { name: "设置" }));
    const shellTrigger = await screen.findByRole("combobox", { name: "终端 shell" });
    await waitFor(() => {
      expect(shellTrigger).toHaveTextContent("Git Bash");
    });
    await user.click(shellTrigger);
    await user.click(
      within(screen.getByRole("listbox")).getByRole("option", { name: "Windows PowerShell 5.1" }),
    );
    await waitFor(() => {
      expect(shellTrigger).toHaveTextContent("Windows PowerShell 5.1");
    });

    await user.click(screen.getByRole("button", { name: "返回对话" }));
    await waitFor(() => {
      expect(detail.querySelector("[data-inline-terminal-prompt]")?.textContent).toBe("➜ zach-agent");
      expect(detail.querySelector("[data-inline-terminal-prompt]")?.getAttribute("data-prompt-syntax")).toBe(
        "powerShell",
      );
      expect(detail.querySelector("[data-inline-terminal-cmd]")?.getAttribute("data-cmd-syntax")).toBe("powerShell");
    });
  });
});
