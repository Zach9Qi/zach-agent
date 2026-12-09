import { act, render, screen, waitFor, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { afterEach, describe, expect, it } from "vitest";

import { THEME_STORAGE_KEY } from "@/lib/theme";

import { App } from "./App";
import {
  pasteInto,
  resetDesktopTestEnv,
  setupDesktopMock,
} from "./tests/desktop-harness.test.helper";

afterEach(() => {
  resetDesktopTestEnv();
});

describe("App 桌面工作台：独立设置页、服务商同步与模型连通测试", () => {
  it("独立设置页隐藏对话侧栏、支持多 Tab 与主题自定义 Select、钥匙串配置、报错保留状态且 localStorage 零密钥", async () => {
    const harness = setupDesktopMock({ platform: "windows", apiKeyConfigured: false });
    render(<App />);

    await screen.findByRole("heading", { level: 1, name: "尚未配置 API 密钥" });
    expect(screen.getByRole("button", { name: "最小化" })).toBeInTheDocument();

    // 从缺密钥空态点击“前往设置”直接进入独立设置全页并落到“模型广场”Tab，聊天侧栏隐藏。
    await userEvent.click(screen.getByRole("button", { name: "前往设置" }));
    expect(await screen.findByRole("heading", { level: 1, name: "模型广场" })).toBeInTheDocument();
    expect(screen.queryByRole("navigation", { name: "侧栏" })).not.toBeInTheDocument();
    expect(screen.getByRole("navigation", { name: "设置导航" })).toBeInTheDocument();
    expect(screen.getByRole("button", { name: "最小化" })).toBeInTheDocument();

    // 切到“关于”Tab 检查桌面运行时信息，再切到“通用”Tab 用主题预览卡切深色主题。
    await userEvent.click(screen.getByRole("tab", { name: "关于" }));
    expect(await screen.findByText("agent-core 0.1.0")).toBeVisible();

    await userEvent.click(screen.getByRole("tab", { name: "通用" }));
    const themeGroup = screen.getByRole("radiogroup", { name: "主题外观" });
    await userEvent.click(within(themeGroup).getByRole("radio", { name: "深色" }));
    expect(document.documentElement.dataset.theme).toBe("dark");
    expect(window.localStorage.getItem(THEME_STORAGE_KEY)).toBe("dark");

    // 切回“模型广场”打开默认配置弹窗，保存密钥后自动关闭并校验重开密码框清空与 localStorage 零密钥。
    await userEvent.click(screen.getByRole("tab", { name: "模型广场" }));
    expect(screen.getByText("未配密钥")).toBeInTheDocument();
    await userEvent.click(screen.getByRole("button", { name: "编辑 Anthropic 默认" }));
    let editDialog = screen.getByRole("dialog", { name: "编辑服务商：Anthropic 默认" });
    await pasteInto(within(editDialog).getByLabelText("API 密钥"), "sk-ant-super-secret-value");
    await userEvent.click(within(editDialog).getByRole("button", { name: "保存配置" }));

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

    await userEvent.click(screen.getByRole("button", { name: "编辑 Anthropic 默认" }));
    editDialog = screen.getByRole("dialog", { name: "编辑服务商：Anthropic 默认" });
    expect((within(editDialog).getByLabelText("API 密钥") as HTMLInputElement).value).toBe("");
    expect(within(editDialog).getByLabelText("API 密钥")).toHaveAttribute(
      "placeholder",
      "已配置，留空保持不变",
    );
    expect(within(editDialog).getByRole("button", { name: "清除" })).toBeVisible();
    expect(within(editDialog).queryByLabelText("Base URL")).toBeNull();
    await userEvent.click(within(editDialog).getByRole("button", { name: "取消" }));
    expect(screen.queryByRole("dialog")).toBeNull();

    // 在新建自定义服务商弹窗中提交非法 Base URL，报错时弹窗保持打开并展示 role=alert。
    await userEvent.click(screen.getByRole("button", { name: "添加服务商" }));
    const customDialog = screen.getByRole("dialog", { name: "添加服务商" });
    await userEvent.click(within(customDialog).getByRole("combobox", { name: "服务商" }));
    await userEvent.click(within(screen.getByRole("listbox")).getByRole("option", { name: "自定义" }));
    harness.failNextSave = {
      code: "INVALID_INPUT",
      message: "baseUrl 仅允许 http:// 或 https:// 协议",
      retryable: false,
    };
    await pasteInto(within(customDialog).getByLabelText("配置名称"), "自定义错误测试");
    const urlInput = within(customDialog).getByLabelText("Base URL");
    await pasteInto(urlInput, "file:///etc/passwd");
    await userEvent.click(within(customDialog).getByRole("button", { name: "保存配置" }));

    expect(await within(customDialog).findByRole("alert")).toHaveTextContent(
      "baseUrl 仅允许 http:// 或 https:// 协议",
    );
    expect(screen.getByRole("dialog", { name: "添加服务商" })).toBeInTheDocument();
  });

  it("支持同协议多配置新增、/v1/models 同步、持久化安全策略保存与输入舱 ModelSwitcher 跨配置切换", async () => {
    const harness = setupDesktopMock({
      platform: "windows",
      apiKeyConfigured: true,
    });
    harness.syncModelsResult = ["claude-sonnet-4-5", "claude-opus-4-1"];
    render(<App />);

    await screen.findByRole("heading", { level: 1, name: "开始新对话" });

    // 从输入舱 ModelSwitcher 顶栏图标入口直达独立设置页“模型广场”Tab。
    await userEvent.click(screen.getByRole("button", { name: "模型配置：claude-sonnet-4-5" }));
    await userEvent.click(screen.getByRole("button", { name: "前往模型广场" }));
    await screen.findByRole("heading", { level: 1, name: "模型广场" });

    // 新增同协议第二个 Anthropic 中转配置（自定义），并先加自定义模型再同步。
    await userEvent.click(screen.getByRole("button", { name: "添加服务商" }));
    await userEvent.click(screen.getByRole("combobox", { name: "服务商" }));
    await userEvent.click(within(screen.getByRole("listbox")).getByRole("option", { name: "自定义" }));
    await pasteInto(screen.getByLabelText("配置名称"), "Anthropic 中转");
    const urlInput = screen.getByLabelText("Base URL");
    await userEvent.clear(urlInput);
    await pasteInto(urlInput, "https://relay.example.com");
    await pasteInto(screen.getByLabelText("API 密钥"), "sk-ant-relay-key");
    await pasteInto(screen.getByLabelText("手动添加模型"), "claude-custom-fast");
    await userEvent.click(screen.getByRole("button", { name: "添加" }));
    await userEvent.click(screen.getByRole("button", { name: "同步模型" }));

    await waitFor(() => {
      expect(harness.syncModelsInputs).toHaveLength(1);
    });
    await userEvent.click(screen.getByRole("button", { name: "保存配置" }));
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

    // 通过设置搜索跨 Tab 定位并修改写入文件默认工具权限（即时自动保存，无需再点保存按钮）。
    await pasteInto(screen.getByRole("searchbox", { name: "搜索设置" }), "file_write");
    const writeGroup = screen.getByRole("radiogroup", { name: "写入文件" });
    await userEvent.click(within(writeGroup).getByRole("radio", { name: "询问" }));
    await waitFor(() => {
      expect(harness.savePolicyInputs).toHaveLength(1);
    });
    expect(harness.savePolicyInputs[0]?.builtinDefaults.fileWrite).toBe("ask");

    // 返回对话并在 ModelSwitcher 切换到新配置同步出来的 claude-opus-4-1 模型。
    await userEvent.click(screen.getByRole("button", { name: "返回对话" }));
    expect(screen.getByRole("button", { name: "模型配置：claude-custom-fast" })).toBeInTheDocument();
    await userEvent.click(screen.getByRole("button", { name: "模型配置：claude-custom-fast" }));
    const switcher = screen.getByRole("dialog", { name: "切换模型" });
    await userEvent.click(within(switcher).getByRole("button", { name: "claude-opus-4-1" }));
    await waitFor(() => {
      expect(harness.setActiveModelInputs).toHaveLength(1);
    });
    expect(harness.setActiveModelInputs[0]?.model).toBe("claude-opus-4-1");
    expect(screen.getByRole("button", { name: "模型配置：claude-opus-4-1" })).toBeInTheDocument();
  });

  it("macOS 独立设置页隐藏窗口三键并在设置导航顶部预留 72px 交通灯安全距", async () => {
    setupDesktopMock({ platform: "macos", apiKeyConfigured: true });
    render(<App />);

    await screen.findByRole("heading", { level: 1, name: "开始新对话" });
    await userEvent.click(screen.getByRole("button", { name: "设置" }));

    const settingsNav = await screen.findByRole("navigation", { name: "设置导航" });
    const dragBar = settingsNav.querySelector("[data-tauri-drag-region]");
    expect(dragBar).toHaveClass("pl-[72px]");
    expect(screen.queryByRole("button", { name: "最小化" })).not.toBeInTheDocument();
    expect(screen.queryByRole("button", { name: "最大化" })).not.toBeInTheDocument();
    expect(screen.queryByRole("button", { name: "关闭" })).not.toBeInTheDocument();
  });

  it("Windows 桌面端在聊天页与设置页之间往返切换时顶栏最大化/还原状态保持同步且不重复查询", async () => {
    const harness = setupDesktopMock({ platform: "windows", apiKeyConfigured: true });
    render(<App />);

    await screen.findByRole("heading", { level: 1, name: "开始新对话" });
    await userEvent.click(screen.getByRole("button", { name: "最大化" }));
    expect(await screen.findByRole("button", { name: "还原" })).toBeInTheDocument();

    const queryCountBeforeSettings = harness.invoke.mock.calls.filter(
      ([cmd]) => cmd === "plugin:window|is_maximized",
    ).length;

    // 切入设置页：直接继承顶层受控最大化态，不触发子 TitleBar 二次查询。
    await userEvent.click(screen.getByRole("button", { name: "设置" }));
    await screen.findByRole("navigation", { name: "设置导航" });
    const settingsRestoreBtn = screen.getByRole("button", { name: "还原" });
    expect(
      harness.invoke.mock.calls.filter(([cmd]) => cmd === "plugin:window|is_maximized").length,
    ).toBe(queryCountBeforeSettings);

    // 在设置页点击“还原”并返回聊天页，顶栏应同步回落为“最大化”。
    await userEvent.click(settingsRestoreBtn);
    expect(await screen.findByRole("button", { name: "最大化" })).toBeInTheDocument();

    await userEvent.click(screen.getByRole("button", { name: "返回对话" }));
    await screen.findByRole("heading", { level: 1, name: "开始新对话" });
    expect(screen.getByRole("button", { name: "最大化" })).toBeInTheDocument();
  });

  it("App 端到端串联 ModelSwitcher 推理强度写入与设置页单轮最大步数保存", async () => {
    const harness = setupDesktopMock({ platform: "windows", apiKeyConfigured: true });
    render(<App />);

    await screen.findByRole("heading", { level: 1, name: "开始新对话" });

    // 输入舱 ModelSwitcher 打开全局「思考」开关并选择“极高”，验证调用 set_reasoning_effort 与触发按钮更新。
    await userEvent.click(screen.getByRole("button", { name: "模型配置：claude-sonnet-4-5" }));
    const switcher = screen.getByRole("dialog", { name: "切换模型" });
    await userEvent.click(within(switcher).getByRole("switch", { name: "思考" }));
    await waitFor(() => {
      expect(harness.setEffortInputs).toEqual([{ effort: "medium" }]);
    });
    await userEvent.click(within(switcher).getByRole("radio", { name: "极高" }));
    await waitFor(() => {
      expect(harness.setEffortInputs).toEqual([{ effort: "medium" }, { effort: "xhigh" }]);
    });
    expect(
      screen.getByRole("button", { name: "模型配置：claude-sonnet-4-5 · 极高" }),
    ).toBeInTheDocument();
    await userEvent.click(within(switcher).getByRole("button", { name: "收藏 claude-sonnet-4-5" }));
    await waitFor(() => {
      expect(harness.setFavoriteInputs).toEqual([
        { profileId: "anthropic-default", model: "claude-sonnet-4-5", favorite: true },
      ]);
    });

    // 关闭模型面板并实际发送消息：后端记录最近使用且前端同步刷新最近使用标签。
    await userEvent.keyboard("{Escape}");
    await pasteInto(screen.getByLabelText("输入消息"), "验证最近使用记录");
    await userEvent.click(screen.getByRole("button", { name: "发送" }));
    await userEvent.click(screen.getByRole("button", { name: "模型配置：claude-sonnet-4-5 · 极高" }));
    const switcherAfterSend = screen.getByRole("dialog", { name: "切换模型" });
    await waitFor(() => {
      expect(
        within(switcherAfterSend).getByRole("button", { name: /最近使用.*1个/ }),
      ).toBeInTheDocument();
    });
    await userEvent.keyboard("{Escape}");

    // 进入设置页“通用”关闭“不限”开关并保存 40 步，验证调用 set_max_steps。
    await userEvent.click(screen.getByRole("button", { name: "设置" }));
    const unlimitedSwitch = await screen.findByRole("switch", { name: "不限" });
    await userEvent.click(unlimitedSwitch);
    await pasteInto(screen.getByLabelText("单轮步数上限"), "40");
    await userEvent.click(screen.getByRole("button", { name: "保存" }));
    await waitFor(() => {
      expect(harness.setMaxStepsInputs).toEqual([{ maxSteps: 40 }]);
    });
  });

  it("设置页保存有效 API 密钥后经 onApiKeyReady 自动清除空白新会话与已有会话的 MISSING_API_KEY 报错且不误清其他错误", async () => {
    const user = userEvent.setup();
    const harness = setupDesktopMock({
      apiKeyConfigured: false,
      initialSessions: [
        { id: "s-1", title: "缺密钥会话", createdAtMs: 2000, updatedAtMs: 2000, isActive: false },
        { id: "s-2", title: "工作区报错会话", createdAtMs: 1000, updatedAtMs: 1000, isActive: false },
      ],
      initialMessages: {
        "s-1": [{ id: "m-1", role: "user", content: "旧提问一" }],
        "s-2": [{ id: "m-2", role: "user", content: "旧提问二" }],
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

  it("保存后自动同步乱序防护：后发 B 胜出时先发 A 的失败、旧模型列表（含返回对话卸载设置页）与改名后迟到刷新均不回写", async () => {
    const user = userEvent.setup();
    const harness = setupDesktopMock({ platform: "windows", apiKeyConfigured: true });
    harness.deferRefresh = true;
    render(<App />);

    await screen.findByRole("heading", { level: 1, name: "开始新对话" });
    await user.click(screen.getByRole("button", { name: "设置" }));
    await user.click(screen.getByRole("tab", { name: "模型广场" }));

    // ---- 路径 (a)：同一配置两次保存触发 deferred A、B -> 先 resolve B 成功、再 reject A 失败 ----
    await user.click(screen.getByRole("button", { name: "编辑 Anthropic 默认" }));
    let dialog = screen.getByRole("dialog", { name: "编辑服务商：Anthropic 默认" });
    await pasteInto(within(dialog).getByLabelText("API 密钥"), "sk-ant-key-A");
    await user.click(within(dialog).getByRole("button", { name: "保存配置" }));
    expect(await screen.findByText("配置已保存，正在同步模型…")).toBeVisible();
    expect(harness.deferredRefreshes).toHaveLength(1);

    // 刷新 A 挂起期间不阻塞操作，再次打开编辑器换新密钥保存触发 B。
    await user.click(screen.getByRole("button", { name: "编辑 Anthropic 默认" }));
    dialog = screen.getByRole("dialog", { name: "编辑服务商：Anthropic 默认" });
    await pasteInto(within(dialog).getByLabelText("API 密钥"), "sk-ant-key-B");
    await user.click(within(dialog).getByRole("button", { name: "保存配置" }));
    expect(harness.deferredRefreshes).toHaveLength(2);

    const refreshA = harness.deferredRefreshes[0];
    const refreshB = harness.deferredRefreshes[1];
    expect(refreshA).toBeDefined();
    expect(refreshB).toBeDefined();

    // 先 resolve B 成功（2 个模型），再 reject A 失败 -> 反馈区保持 B 的成功条数且无 role=alert。
    await act(async () => {
      refreshB?.resolve(["claude-b-1", "claude-b-2"]);
    });
    expect(await screen.findByRole("status")).toHaveTextContent("配置已保存，已同步 2 个模型");

    await act(async () => {
      refreshA?.reject({
        code: "PROVIDER_ERROR",
        message: "先发 A 超时",
        retryable: true,
      });
    });
    expect(screen.getByRole("status")).toHaveTextContent("配置已保存，已同步 2 个模型");
    expect(screen.queryByRole("alert")).toBeNull();

    // ---- 路径 (b-1)：留在设置页时先 resolve D（3 个新模型）、再 resolve C（1 个旧模型） ----
    await user.click(screen.getByRole("button", { name: "编辑 Anthropic 默认" }));
    dialog = screen.getByRole("dialog", { name: "编辑服务商：Anthropic 默认" });
    await pasteInto(within(dialog).getByLabelText("API 密钥"), "sk-ant-key-C");
    await user.click(within(dialog).getByRole("button", { name: "保存配置" }));

    await user.click(screen.getByRole("button", { name: "编辑 Anthropic 默认" }));
    dialog = screen.getByRole("dialog", { name: "编辑服务商：Anthropic 默认" });
    await pasteInto(within(dialog).getByLabelText("API 密钥"), "sk-ant-key-D");
    await user.click(within(dialog).getByRole("button", { name: "保存配置" }));
    expect(harness.deferredRefreshes).toHaveLength(4);

    const refreshC = harness.deferredRefreshes[2];
    const refreshD = harness.deferredRefreshes[3];

    await act(async () => {
      refreshD?.resolve(["claude-d-1", "claude-d-2", "claude-d-3"]);
    });
    expect(await screen.findByRole("status")).toHaveTextContent("配置已保存，已同步 3 个模型");

    await act(async () => {
      refreshC?.resolve(["claude-c-stale"]);
    });
    expect(screen.getByRole("status")).toHaveTextContent("配置已保存，已同步 3 个模型");

    // ---- 路径 (b-2)：再次触发两次刷新 E、F -> 先 resolve F -> 点击“返回对话”卸载设置页 -> 再 resolve E ----
    await user.click(screen.getByRole("button", { name: "编辑 Anthropic 默认" }));
    dialog = screen.getByRole("dialog", { name: "编辑服务商：Anthropic 默认" });
    await pasteInto(within(dialog).getByLabelText("API 密钥"), "sk-ant-key-E");
    await user.click(within(dialog).getByRole("button", { name: "保存配置" }));

    await user.click(screen.getByRole("button", { name: "编辑 Anthropic 默认" }));
    dialog = screen.getByRole("dialog", { name: "编辑服务商：Anthropic 默认" });
    await pasteInto(within(dialog).getByLabelText("API 密钥"), "sk-ant-key-F");
    await user.click(within(dialog).getByRole("button", { name: "保存配置" }));
    expect(harness.deferredRefreshes).toHaveLength(6);

    const refreshE = harness.deferredRefreshes[4];
    const refreshF = harness.deferredRefreshes[5];

    await act(async () => {
      refreshF?.resolve(["claude-f-latest", "claude-f-mini"]);
    });
    expect(await screen.findByRole("status")).toHaveTextContent("配置已保存，已同步 2 个模型");

    // 点击“返回对话”卸载 SettingsView 与 ProviderProfilesSection，随后过期 E 返回旧模型列表。
    await user.click(screen.getByRole("button", { name: "返回对话" }));
    await screen.findByRole("heading", { level: 1, name: "开始新对话" });

    await act(async () => {
      refreshE?.resolve(["claude-e-stale-overwrite"]);
    });

    // 打开 ModelSwitcher 验证全局 runtimeStatus 与列表仍保持 F 的新模型，不被 E 回写。
    await user.click(screen.getByRole("button", { name: /模型配置：/ }));
    const switcher = screen.getByRole("dialog", { name: "切换模型" });
    expect(within(switcher).getByText("claude-f-latest")).toBeVisible();
    expect(within(switcher).getByText("claude-f-mini")).toBeVisible();
    expect(within(switcher).queryByText("claude-e-stale-overwrite")).toBeNull();

    // ---- 路径 (c)：刷新进行中对同一配置仅改名保存（递增序号不触发新刷新），迟到旧刷新不得把配置名回写 ----
    await user.click(within(switcher).getByRole("button", { name: "前往模型广场" }));
    await screen.findByRole("heading", { level: 1, name: "模型广场" });
    await user.click(screen.getByRole("button", { name: "编辑 Anthropic 默认" }));
    dialog = screen.getByRole("dialog", { name: "编辑服务商：Anthropic 默认" });
    await pasteInto(within(dialog).getByLabelText("API 密钥"), "sk-ant-key-G");
    await user.click(within(dialog).getByRole("button", { name: "保存配置" }));
    expect(harness.deferredRefreshes).toHaveLength(7);
    const refreshG = harness.deferredRefreshes[6];

    // 仅改名保存，不触发新的 refresh，但 handleSaveProfile 递增该配置序号使 G 过期。
    await user.click(screen.getByRole("button", { name: "编辑 Anthropic 默认" }));
    dialog = screen.getByRole("dialog", { name: "编辑服务商：Anthropic 默认" });
    const nameInput = within(dialog).getByLabelText("配置名称");
    await user.clear(nameInput);
    await pasteInto(nameInput, "Anthropic 改名后");
    await user.click(within(dialog).getByRole("button", { name: "保存配置" }));
    expect(harness.deferredRefreshes).toHaveLength(7);
    expect(screen.getByRole("article", { name: "Anthropic 改名后" })).toBeVisible();
    expect(screen.getByRole("status")).toHaveTextContent("配置已保存");

    await act(async () => {
      refreshG?.resolve(["claude-g-stale"], "Anthropic 默认");
    });
    expect(screen.getByRole("article", { name: "Anthropic 改名后" })).toBeVisible();
    expect(screen.getByRole("status")).toHaveTextContent("配置已保存");
  });

  it("刷新进行中删除同一配置递增序号：迟到的在途刷新失败或返回均不弹窗报错也不复活已删配置", async () => {
    const user = userEvent.setup();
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
    const user = userEvent.setup();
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
});
