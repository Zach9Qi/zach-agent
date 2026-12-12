import { fireEvent, render, screen, waitFor, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { describe, expect, it, vi } from "vitest";

import type { RuntimeStatusDto } from "@/types/ipc-provider";
import type { TerminalShellsDto } from "@/types/ipc-terminal";

import { AttachmentRetentionGroup } from "./AttachmentRetentionGroup";
import { SettingsView } from "./SettingsView";
import {
  basePolicy,
  baseStatus,
  baseTerminalShells,
  buildSettingsProps,
  pasteInto,
  pickCustomSelectOption,
  renderSettings,
} from "./tests/settings-harness.test.helper";

describe("SettingsView 导航、搜索、通用步数上限与状态提示", () => {
  it("独立导航含返回图标与 4 个分类 Tab，支持外观切换、多配置展示与关于 slot", async () => {
    const user = userEvent.setup({ delay: null });
    const { onThemeChange, onBack } = renderSettings();

    const nav = screen.getByRole("navigation", { name: "设置导航" });
    expect(within(nav).getByRole("tab", { name: "通用" })).toHaveAttribute("aria-selected", "true");
    expect(within(nav).getByRole("tab", { name: "模型广场" })).toBeInTheDocument();
    expect(within(nav).getByRole("tab", { name: "安全与权限" })).toBeInTheDocument();
    expect(within(nav).getByRole("tab", { name: "关于" })).toBeInTheDocument();

    // 默认落在“通用”Tab，通过微型窗口视觉预览卡切换外观。
    expect(screen.getByRole("heading", { level: 1, name: "通用" })).toBeInTheDocument();
    const themeGroup = screen.getByRole("radiogroup", { name: "主题外观" });
    const darkRadio = within(themeGroup).getByRole("radio", { name: "深色" });
    await user.click(darkRadio);
    expect(onThemeChange).toHaveBeenCalledWith("dark");
    darkRadio.focus();
    await user.keyboard("{ArrowLeft}");
    expect(onThemeChange).toHaveBeenLastCalledWith("light");

    // 切到“关于”Tab 验证 slot 内容可见。
    await user.click(within(nav).getByRole("tab", { name: "关于" }));
    expect(screen.getByRole("heading", { level: 1, name: "关于" })).toBeInTheDocument();
    expect(screen.getByText("版本槽位内容")).toBeVisible();

    // 切到“模型广场”Tab，校验同协议多服务商卡片（不再内联展开）与独立模型测试区。
    await user.click(within(nav).getByRole("tab", { name: "模型广场" }));
    expect(screen.getByRole("heading", { level: 1, name: "模型广场" })).toBeInTheDocument();
    expect(screen.getByRole("article", { name: "Anthropic 官方" })).toBeVisible();
    expect(screen.getByRole("article", { name: "Anthropic 公司中转" })).toBeVisible();
    expect(screen.getByRole("article", { name: "OpenAI Chat 网关" })).toBeVisible();
    expect(screen.queryByRole("button", { name: /展开 .* 模型列表/ })).toBeNull();
    expect(screen.getByRole("region", { name: "模型测试" })).toBeVisible();

    // 点击顶栏返回图标按钮触发 onBack。
    await user.click(screen.getByRole("button", { name: "返回对话" }));
    expect(onBack).toHaveBeenCalledOnce();
  });

  it("支持跨分类实时搜索设置项、直接交互、空结果态与键盘方向键切 Tab，切 Tab 保留未保存草稿", async () => {
    const user = userEvent.setup({ delay: null });
    const { onThemeChange } = renderSettings();

    const searchInput = screen.getByRole("searchbox", { name: "搜索设置" });

    // 搜索“深色”跨分类直达通用外观并可直接在搜索结果里修改主题。
    await pasteInto(user, searchInput, "深色");
    expect(screen.getByRole("heading", { level: 1, name: "搜索结果" })).toBeInTheDocument();
    const searchedThemeGroup = screen.getByRole("radiogroup", { name: "主题外观" });
    expect(searchedThemeGroup).toBeVisible();
    await user.click(within(searchedThemeGroup).getByRole("radio", { name: "浅色" }));
    expect(onThemeChange).toHaveBeenCalledWith("light");

    // 搜索“敏感文件保护”与“工作区信任”精准命中对应真实分组。
    await user.clear(searchInput);
    await pasteInto(user, searchInput, "敏感文件保护");
    expect(screen.getByText("敏感文件保护")).toBeVisible();
    expect(screen.getByLabelText("新增敏感文件保护路径")).toBeVisible();

    await user.clear(searchInput);
    await pasteInto(user, searchInput, "工作区信任");
    expect(screen.getByText("工作区持久信任")).toBeVisible();

    // 搜索模型名“deepseek”命中 OpenAI Chat 网关配置，不暴露不匹配分类。
    await user.clear(searchInput);
    await pasteInto(user, searchInput, "deepseek");
    expect(screen.getByRole("article", { name: "OpenAI Chat 网关" })).toBeVisible();
    expect(screen.queryByRole("radiogroup", { name: "主题外观" })).not.toBeInTheDocument();

    // 点击“查看全部”退出搜索并跳入“模型广场”分类。
    await user.click(screen.getByRole("button", { name: "进入模型广场分类" }));
    expect(searchInput).toHaveValue("");
    expect(screen.getByRole("heading", { level: 1, name: "模型广场" })).toBeInTheDocument();

    // 切到“通用”修改未保存的步数草稿，切换 Tab 后返回仍保留未保存草稿。
    await user.click(screen.getByRole("tab", { name: "通用" }));
    await user.click(screen.getByRole("switch", { name: "不限" }));
    await pasteInto(user, screen.getByLabelText("单轮步数上限"), "35");
    await user.click(screen.getByRole("tab", { name: "安全与权限" }));
    await user.click(screen.getByRole("tab", { name: "通用" }));
    expect(screen.getByLabelText("单轮步数上限")).toHaveValue("35");
    await user.click(screen.getByRole("tab", { name: "安全与权限" }));

    // 搜索不存在关键词展示空态与清除搜索按钮。
    await pasteInto(user, searchInput, "不存在的设置项xyz");
    expect(screen.getByRole("heading", { level: 2, name: "未找到匹配的设置项" })).toBeVisible();
    await user.click(screen.getByRole("button", { name: "清除搜索" }));
    expect(searchInput).toHaveValue("");
    expect(screen.getByRole("heading", { level: 1, name: "安全与权限" })).toBeInTheDocument();

    // Tab 列表支持 ArrowDown / Home / End 键盘导航。
    const securityTab = screen.getByRole("tab", { name: "安全与权限" });
    securityTab.focus();
    await user.keyboard("{ArrowDown}");
    expect(screen.getByRole("tab", { name: "关于" })).toHaveFocus();
    expect(screen.getByRole("heading", { level: 1, name: "关于" })).toBeInTheDocument();
    await user.keyboard("{Home}");
    expect(screen.getByRole("tab", { name: "通用" })).toHaveFocus();
  });

  it("桌面端加载中/读取失败及浏览器预览模式均禁用写操作并准确提示", async () => {
    const user = userEvent.setup({ delay: null });
    const { rerender } = renderSettings({
      initialTab: "providers",
      isDesktop: true,
      runtimeStatus: null,
      runtimeLoading: true,
      runtimeError: null,
      securityPolicy: null,
      securityPolicyLoading: true,
      securityPolicyError: null,
      aboutSlot: null,
    });

    expect(screen.getByText("正在读取服务商配置")).toBeVisible();
    expect(screen.getByRole("button", { name: "添加服务商" })).toBeDisabled();

    await user.click(screen.getByRole("tab", { name: "安全与权限" }));
    expect(screen.getByText("正在读取权限配置")).toBeVisible();
    expect(
      within(screen.getByRole("radiogroup", { name: "新会话默认权限模式" })).getByRole("radio", {
        name: "仅查看",
      }),
    ).toBeDisabled();

    rerender(
      <SettingsView
        {...buildSettingsProps({
          isDesktop: true,
          runtimeStatus: null,
          runtimeLoading: false,
          runtimeError: {
            code: "STORAGE_ERROR",
            message: "connection.json 权限不足",
            retryable: false,
          },
          securityPolicy: null,
          securityPolicyLoading: false,
          securityPolicyError: {
            code: "STORAGE_ERROR",
            message: "policy.json 权限不足",
            retryable: false,
          },
          aboutSlot: null,
        }).props}
      />,
    );

    expect(screen.getByRole("alert")).toHaveTextContent("无法读取安全策略：policy.json 权限不足");
    expect(
      within(screen.getByRole("radiogroup", { name: "新会话默认权限模式" })).getByRole("radio", {
        name: "仅查看",
      }),
    ).toBeDisabled();

    await user.click(screen.getByRole("tab", { name: "模型广场" }));
    expect(screen.getByRole("alert")).toHaveTextContent(
      "无法读取服务商配置：connection.json 权限不足",
    );
    expect(screen.getByRole("button", { name: "添加服务商" })).toBeDisabled();

    // 浏览器预览态不报红框 alert，仅展示平静状态提示并禁用持久化按钮。
    rerender(
      <SettingsView
        {...buildSettingsProps({
          isDesktop: false,
          runtimeStatus: null,
          runtimeLoading: false,
          runtimeError: null,
          securityPolicy: null,
          securityPolicyLoading: false,
          securityPolicyError: null,
          aboutSlot: null,
        }).props}
      />,
    );

    expect(screen.queryByRole("alert")).toBeNull();
    const providersPanel = screen.getByRole("tabpanel", { name: "模型广场" });
    expect(within(providersPanel).getByText("桌面应用中可用")).toBeVisible();
    expect(screen.getByRole("button", { name: "添加服务商" })).toBeDisabled();

    await user.click(screen.getByRole("tab", { name: "安全与权限" }));
    expect(screen.queryByRole("alert")).toBeNull();
    const securityPanel = screen.getByRole("tabpanel", { name: "安全与权限" });
    expect(within(securityPanel).getByText("桌面应用中可用")).toBeVisible();
    expect(
      within(screen.getByRole("radiogroup", { name: "新会话默认权限模式" })).getByRole("radio", {
        name: "仅查看",
      }),
    ).toBeDisabled();
  });

  it("macOS 与 Windows 平台设置顶栏均挂载拖拽区与返回对话入口", () => {
    const { rerender } = renderSettings({ platform: "macos" });
    const macHeader = screen
      .getAllByRole("banner")
      .find((node) => node.hasAttribute("data-tauri-drag-region"));
    expect(macHeader).toBeDefined();
    if (macHeader) {
      expect(within(macHeader).getByRole("button", { name: "返回对话" })).toBeVisible();
    }

    rerender(
      <SettingsView
        {...buildSettingsProps({
          isDesktop: true,
          platform: "windows",
          runtimeStatus: baseStatus,
          securityPolicy: basePolicy,
          aboutSlot: null,
        }).props}
      />,
    );
    const winHeader = screen
      .getAllByRole("banner")
      .find((node) => node.hasAttribute("data-tauri-drag-region"));
    expect(winHeader).toBeDefined();
    if (winHeader) {
      expect(within(winHeader).getByRole("button", { name: "返回对话" })).toBeVisible();
    }
  });

  it("通用 Tab 单轮步数上限支持不限开关收放、整数校验、持久化保存与搜索命中", async () => {
    const user = userEvent.setup({ delay: null });
    const onSetMaxSteps = vi.fn().mockResolvedValue(undefined);
    renderSettings({
      initialTab: "general",
      onSetMaxSteps,
      aboutSlot: null,
    });

    // 默认 maxSteps === null：开关开启且收起数值输入与保存按钮。
    const unlimitedSwitch = screen.getByRole("switch", { name: "不限" });
    expect(unlimitedSwitch).toHaveAttribute("aria-checked", "true");
    expect(screen.queryByLabelText("单轮步数上限")).toBeNull();
    expect(screen.queryByRole("button", { name: "保存" })).toBeNull();

    // 关闭“不限”开关后展开输入框，尚未提交不触发命令。
    await user.click(unlimitedSwitch);
    expect(unlimitedSwitch).toHaveAttribute("aria-checked", "false");
    const stepsInput = screen.getByLabelText("单轮步数上限");
    const saveButton = screen.getByRole("button", { name: "保存" });
    expect(stepsInput).toBeEnabled();
    expect(onSetMaxSteps).not.toHaveBeenCalled();

    // 越界与非整数输入均就地报错且不调用命令。
    for (const invalid of ["0", "12.5"]) {
      await user.clear(stepsInput);
      await pasteInto(user, stepsInput, invalid);
      await user.click(saveButton);
      expect(screen.getByRole("alert")).toHaveTextContent("步数上限须为 1 到 1000 之间的整数");
      expect(onSetMaxSteps).not.toHaveBeenCalled();
    }

    // 合法整数：IME 合成态回车不误触发提交，点击保存调用 set_max_steps(25)。
    await user.clear(stepsInput);
    await pasteInto(user, stepsInput, "25");
    fireEvent.keyDown(stepsInput, { key: "Enter", isComposing: true });
    expect(onSetMaxSteps).not.toHaveBeenCalled();
    await user.click(saveButton);
    expect(onSetMaxSteps).toHaveBeenCalledWith(25);
    expect(screen.getByRole("status")).toHaveTextContent("已保存为 25 步");

    // 重新打开“不限”开关立即调用 set_max_steps(null) 并收起输入框。
    await user.click(unlimitedSwitch);
    expect(onSetMaxSteps).toHaveBeenLastCalledWith(null);
    expect(unlimitedSwitch).toHaveAttribute("aria-checked", "true");
    expect(screen.queryByLabelText("单轮步数上限")).toBeNull();

    // 搜索“步数”精准命中“单轮步数上限”行并隐藏无关外观组。
    const searchInput = screen.getByRole("searchbox", { name: "搜索设置" });
    await pasteInto(user, searchInput, "步数");
    expect(screen.getByRole("switch", { name: "不限" })).toBeVisible();
    expect(screen.queryByRole("radiogroup", { name: "主题外观" })).not.toBeInTheDocument();

    // 在搜索“外观”隐藏执行分组再清空搜索后，未保存的开关与输入草稿须完整保留。
    await user.clear(searchInput);
    await user.click(unlimitedSwitch);
    const draftStepsInput = screen.getByLabelText("单轮步数上限");
    await user.clear(draftStepsInput);
    await pasteInto(user, draftStepsInput, "45");
    await pasteInto(user, searchInput, "外观");
    expect(screen.getByRole("radiogroup", { name: "主题外观" })).toBeVisible();
    expect(screen.queryByRole("switch", { name: "不限" })).not.toBeInTheDocument();
    await user.clear(searchInput);
    expect(screen.getByRole("switch", { name: "不限" })).toHaveAttribute("aria-checked", "false");
    expect(screen.getByLabelText("单轮步数上限")).toHaveValue("45");
  });

  it("通用 Tab 单轮步数上限支持非空初值回显、外部状态刷新同步与 onSetMaxSteps 失败回滚", async () => {
    const user = userEvent.setup({ delay: null });
    const onSetMaxSteps = vi.fn().mockResolvedValue(undefined);
    const initialStatus: RuntimeStatusDto = { ...baseStatus, maxSteps: 40 };

    const { rerender } = renderSettings({
      initialTab: "general",
      runtimeStatus: initialStatus,
      onSetMaxSteps,
      aboutSlot: null,
    });

    const unlimitedSwitch = screen.getByRole("switch", { name: "不限" });
    const stepsInput = screen.getByLabelText("单轮步数上限");
    const saveButton = screen.getByRole("button", { name: "保存" });
    expect(unlimitedSwitch).toHaveAttribute("aria-checked", "false");
    expect(stepsInput).toBeEnabled();
    expect(stepsInput).toHaveValue("40");

    // 1. 从非空步数点击“不限”但后端拒绝时，开关须回滚为关闭并展示 role=alert，不出现成功提示。
    onSetMaxSteps.mockRejectedValueOnce({
      code: "STORAGE_ERROR",
      message: "写入 connection.json 失败",
      retryable: false,
    });
    await user.click(unlimitedSwitch);
    expect(onSetMaxSteps).toHaveBeenCalledWith(null);
    expect(await screen.findByRole("alert")).toHaveTextContent("写入 connection.json 失败");
    expect(unlimitedSwitch).toHaveAttribute("aria-checked", "false");
    expect(screen.getByLabelText("单轮步数上限")).toBeEnabled();
    expect(screen.queryByText(/已设为不限/)).toBeNull();

    // 2. 保存新数值但后端拒绝时，展示 role=alert 且不显示已保存 status。
    onSetMaxSteps.mockRejectedValueOnce({
      code: "STORAGE_ERROR",
      message: "步数保存失败",
      retryable: false,
    });
    const currentInput = screen.getByLabelText("单轮步数上限");
    await user.clear(currentInput);
    await pasteInto(user, currentInput, "60");
    await user.click(screen.getByRole("button", { name: "保存" }));
    expect(onSetMaxSteps).toHaveBeenLastCalledWith(60);
    expect(await screen.findByRole("alert")).toHaveTextContent("步数保存失败");
    expect(screen.queryByText(/已保存为/)).toBeNull();
    void saveButton;

    // 3. 外部 runtimeStatus.maxSteps 变更时，输入框与不限开关同步刷新。
    const updatedStatus: RuntimeStatusDto = { ...baseStatus, maxSteps: 120 };
    rerender(
      <SettingsView
        {...buildSettingsProps({
          isDesktop: true,
          platform: "windows",
          initialTab: "general",
          runtimeStatus: updatedStatus,
          securityPolicy: basePolicy,
          onSetMaxSteps,
          aboutSlot: null,
        }).props}
      />,
    );
    expect(screen.getByRole("switch", { name: "不限" })).toHaveAttribute("aria-checked", "false");
    expect(screen.getByLabelText("单轮步数上限")).toHaveValue("120");
  });

  it("通用 Tab 受控终端 shell 选择隐藏不可用候选、展示对应图标并支持保存与失败回滚", async () => {
    const user = userEvent.setup({ delay: null });
    const initialShells: TerminalShellsDto = {
      ...baseTerminalShells,
      options: baseTerminalShells.options.map((opt) =>
        opt.id === "gitBash" ? { ...opt, available: false, path: null } : opt,
      ),
    };
    const ps51Option = initialShells.options.find((opt) => opt.id === "windowsPowerShell") ?? null;
    const onSetTerminalShell = vi
      .fn()
      .mockResolvedValueOnce({
        ...initialShells,
        selected: "windowsPowerShell",
        effective: ps51Option,
        selectedUnavailable: false,
      })
      .mockRejectedValueOnce({
        code: "INVALID_INPUT",
        message: "当前系统未检测到可用的「PowerShell 7」",
        retryable: false,
      });

    renderSettings({
      initialTab: "general",
      terminalShells: initialShells,
      onSetTerminalShell,
      aboutSlot: null,
    });

    const trigger = screen.getByRole("combobox", { name: "终端 shell" });
    expect(trigger).toHaveTextContent("自动（PowerShell 7）");
    expect(trigger.querySelector('svg[data-terminal-shell-icon="auto"]')).not.toBeNull();

    // 展开后未检测到的 Git Bash 直接不显示，可用项带各自终端图标。
    await user.click(trigger);
    const listbox = screen.getByRole("listbox");
    expect(within(listbox).queryByRole("option", { name: /Git Bash/ })).toBeNull();
    const pwshOpt = within(listbox).getByRole("option", { name: "PowerShell 7" });
    const ps51Opt = within(listbox).getByRole("option", { name: "Windows PowerShell 5.1" });
    expect(pwshOpt.querySelector('svg[data-terminal-shell-icon="pwsh"]')).not.toBeNull();
    expect(
      ps51Opt.querySelector('svg[data-terminal-shell-icon="windowsPowerShell"]'),
    ).not.toBeNull();

    // 选择可用项后调用 onSetTerminalShell，触发器切为对应图标与名称。
    await user.click(ps51Opt);
    expect(onSetTerminalShell).toHaveBeenCalledWith("windowsPowerShell");
    expect(trigger).toHaveTextContent("Windows PowerShell 5.1");
    expect(
      trigger.querySelector('svg[data-terminal-shell-icon="windowsPowerShell"]'),
    ).not.toBeNull();

    // 后端返回 INVALID_INPUT 时回滚到上一次成功值并显示错误原因。
    await pickCustomSelectOption(user, "终端 shell", "PowerShell 7");
    expect(onSetTerminalShell).toHaveBeenLastCalledWith("pwsh");
    expect(await screen.findByRole("alert")).toHaveTextContent(
      "当前系统未检测到可用的「PowerShell 7」",
    );
    expect(trigger).toHaveTextContent("Windows PowerShell 5.1");

    // 搜索“Git Bash”显示终端分组。
    const searchInput = screen.getByRole("searchbox", { name: "搜索设置" });
    await pasteInto(user, searchInput, "Git Bash");
    expect(screen.getByRole("combobox", { name: "终端 shell" })).toBeVisible();
  });

  it("通用 Tab 受控终端支持失效回退显示、点选自动清除失效偏好、无可用提示与非桌面禁用态", async () => {
    const user = userEvent.setup({ delay: null });
    const fallbackShells: TerminalShellsDto = {
      ...baseTerminalShells,
      selected: "gitBash",
      selectedUnavailable: true,
      options: baseTerminalShells.options.map((opt) =>
        opt.id === "gitBash" ? { ...opt, available: false, path: null } : opt,
      ),
    };
    const onSetTerminalShell = vi.fn().mockResolvedValueOnce({
      ...fallbackShells,
      selected: null,
      selectedUnavailable: false,
    });

    const { rerender } = renderSettings({
      initialTab: "general",
      terminalShells: fallbackShells,
      onSetTerminalShell,
      aboutSlot: null,
    });
    const trigger = screen.getByRole("combobox", { name: "终端 shell" });
    expect(trigger).toHaveTextContent("自动（PowerShell 7）");
    expect(screen.getByRole("status")).toHaveTextContent("Git Bash");
    expect(screen.getByRole("status")).toHaveTextContent("PowerShell 7");

    // 失效回退态下点击“自动（PowerShell 7）”应调用 onSetTerminalShell(null) 清除失效偏好并消去提示。
    await user.click(trigger);
    const listbox = screen.getByRole("listbox");
    expect(within(listbox).queryByRole("option", { name: /Git Bash/ })).toBeNull();
    await user.click(within(listbox).getByRole("option", { name: "自动（PowerShell 7）" }));
    expect(onSetTerminalShell).toHaveBeenCalledWith(null);
    expect(screen.queryByRole("status")).toBeNull();

    rerender(
      <SettingsView
        {...buildSettingsProps({
          isDesktop: true,
          initialTab: "general",
          runtimeStatus: baseStatus,
          securityPolicy: basePolicy,
          terminalShells: {
            selected: null,
            effective: null,
            selectedUnavailable: false,
            options: baseTerminalShells.options.map((opt) => ({
              ...opt,
              available: false,
              path: null,
            })),
          },
          aboutSlot: null,
        }).props}
      />,
    );
    expect(screen.getByRole("status")).toHaveTextContent("不可用");

    rerender(
      <SettingsView
        {...buildSettingsProps({
          isDesktop: false,
          initialTab: "general",
          runtimeStatus: null,
          securityPolicy: null,
          terminalShells: null,
          aboutSlot: null,
        }).props}
      />,
    );
    expect(screen.getByRole("combobox", { name: "终端 shell" })).toBeDisabled();
  });

  it("通用 Tab 上下文压缩支持阈值 50–85 校验、点击/回车保存与开关即时保存/失败回滚", async () => {
    const user = userEvent.setup({ delay: null });
    const onSetCompactionSettings = vi.fn(
      async (input: { autoCompactEnabled: boolean; autoCompactThresholdPercent: number }) => ({
        ...baseStatus,
        autoCompactEnabled: input.autoCompactEnabled,
        autoCompactThresholdPercent: input.autoCompactThresholdPercent,
      }),
    );

    renderSettings({
      initialTab: "general",
      onSetCompactionSettings,
      aboutSlot: null,
    });

    const autoSwitch = screen.getByRole("switch", { name: "自动压缩上下文" });
    const thresholdInput = screen.getByLabelText("自动压缩触发阈值");
    const saveThresholdBtn = screen.getByRole("button", { name: "保存阈值" });
    expect(autoSwitch).toHaveAttribute("aria-checked", "true");
    expect(thresholdInput).toHaveValue("85");

    for (const invalid of ["49", "86"]) {
      await user.clear(thresholdInput);
      await pasteInto(user, thresholdInput, invalid);
      await user.click(saveThresholdBtn);
      expect(screen.getByRole("alert")).toBeVisible();
      expect(onSetCompactionSettings).not.toHaveBeenCalled();
    }

    await user.clear(thresholdInput);
    await pasteInto(user, thresholdInput, "75");
    await user.click(saveThresholdBtn);
    expect(onSetCompactionSettings).toHaveBeenCalledWith({
      autoCompactEnabled: true,
      autoCompactThresholdPercent: 75,
    });
    expect(screen.queryByRole("alert")).toBeNull();

    await user.clear(thresholdInput);
    await pasteInto(user, thresholdInput, "60");
    await user.keyboard("{Enter}");
    expect(onSetCompactionSettings).toHaveBeenLastCalledWith({
      autoCompactEnabled: true,
      autoCompactThresholdPercent: 60,
    });

    // 开关切换使用最近持久化阈值（不携带未保存非法草稿），关闭后隐藏阈值行。
    await user.clear(thresholdInput);
    await pasteInto(user, thresholdInput, "99");
    await user.click(autoSwitch);
    expect(onSetCompactionSettings).toHaveBeenLastCalledWith({
      autoCompactEnabled: false,
      autoCompactThresholdPercent: 60,
    });
    expect(autoSwitch).toHaveAttribute("aria-checked", "false");
    expect(screen.queryByLabelText("自动压缩触发阈值")).toBeNull();

    onSetCompactionSettings.mockRejectedValueOnce({
      code: "STORAGE_ERROR",
      message: "写入 settings.json 失败",
      retryable: false,
    });
    await user.click(autoSwitch);
    expect(await screen.findByRole("alert")).toHaveTextContent("写入 settings.json 失败");
    expect(autoSwitch).toHaveAttribute("aria-checked", "false");
    expect(screen.queryByLabelText("自动压缩触发阈值")).toBeNull();
  });

  it("通用 Tab 上下文压缩支持外部刷新同步、搜索命中与非桌面禁用态", async () => {
    const user = userEvent.setup({ delay: null });
    const { rerender } = renderSettings({
      initialTab: "general",
      aboutSlot: null,
    });

    rerender(
      <SettingsView
        {...buildSettingsProps({
          isDesktop: true,
          initialTab: "general",
          runtimeStatus: {
            ...baseStatus,
            autoCompactEnabled: true,
            autoCompactThresholdPercent: 70,
          },
          aboutSlot: null,
        }).props}
      />,
    );
    expect(screen.getByRole("switch", { name: "自动压缩上下文" })).toHaveAttribute(
      "aria-checked",
      "true",
    );
    expect(screen.getByLabelText("自动压缩触发阈值")).toHaveValue("70");

    const searchInput = screen.getByRole("searchbox", { name: "搜索设置" });
    await pasteInto(user, searchInput, "上下文压缩");
    expect(screen.getByRole("switch", { name: "自动压缩上下文" })).toBeVisible();
    expect(screen.queryByRole("radiogroup", { name: "主题外观" })).not.toBeInTheDocument();
    expect(screen.queryByRole("switch", { name: "不限" })).not.toBeInTheDocument();

    await user.clear(searchInput);
    rerender(
      <SettingsView
        {...buildSettingsProps({
          isDesktop: false,
          initialTab: "general",
          runtimeStatus: null,
          securityPolicy: null,
          aboutSlot: null,
        }).props}
      />,
    );
    expect(screen.getByRole("switch", { name: "自动压缩上下文" })).toBeDisabled();
    expect(screen.getByLabelText("自动压缩触发阈值")).toBeDisabled();
  });

  it("4 个分类 Tab 按需懒挂：冷启动仅挂载当前 Tab，切 Tab 或搜索命中后再挂载，离页保活草稿不丢失", async () => {
    const user = userEvent.setup({ delay: null });
    let aboutMountCount = 0;
    function AboutProbe() {
      aboutMountCount += 1;
      return <div data-about-probe>关于探针内容</div>;
    }

    const { container, rerender } = renderSettings({
      initialTab: "general",
      aboutSlot: <AboutProbe />,
    });

    // 1. 冷启动默认“通用”Tab：其余 3 个面板子树零提前挂载（即使含 hidden DOM 查询也不存在）。
    expect(screen.getByRole("radiogroup", { name: "主题外观" })).toBeVisible();
    expect(container.querySelector('[aria-label="模型测试"]')).toBeNull();
    expect(screen.queryByRole("button", { name: "添加服务商", hidden: true })).toBeNull();
    expect(screen.queryByRole("radiogroup", { name: "新会话默认权限模式", hidden: true })).toBeNull();
    expect(container.querySelector("[data-about-probe]")).toBeNull();
    expect(aboutMountCount).toBe(0);

    // 2. 搜索命中“安全与权限”时才挂载安全面板，未命中的模型广场与关于仍未挂载。
    const searchInput = screen.getByRole("searchbox", { name: "搜索设置" });
    await pasteInto(user, searchInput, "敏感文件保护");
    const protectedInput = screen.getByLabelText("新增敏感文件保护路径");
    expect(protectedInput).toBeVisible();
    await pasteInto(user, protectedInput, "**/*.draft-secret");
    expect(screen.queryByRole("button", { name: "添加服务商", hidden: true })).toBeNull();
    expect(aboutMountCount).toBe(0);

    // 清空搜索回到“通用”后，已挂载的安全面板继续以 hidden 保活且未保存输入草稿完整保留。
    await user.clear(searchInput);
    expect(screen.getByRole("heading", { level: 1, name: "通用" })).toBeVisible();
    await user.click(screen.getByRole("tab", { name: "安全与权限" }));
    expect(screen.getByLabelText("新增敏感文件保护路径")).toHaveValue("**/*.draft-secret");

    // 3. 点击切至“模型广场”后才挂载服务商面板，“关于”仍未挂载。
    await user.click(screen.getByRole("tab", { name: "模型广场" }));
    expect(screen.getByRole("region", { name: "模型测试" })).toBeVisible();
    expect(aboutMountCount).toBe(0);

    // 4. 受控 activeTab 切到“关于”后首次挂载，再切回“通用”仍保活不卸载。
    rerender(
      <SettingsView
        {...buildSettingsProps({
          activeTab: "about",
          aboutSlot: <AboutProbe />,
        }).props}
      />,
    );
    expect(screen.getByText("关于探针内容")).toBeVisible();
    expect(aboutMountCount).toBeGreaterThanOrEqual(1);

    rerender(
      <SettingsView
        {...buildSettingsProps({
          activeTab: "general",
          aboutSlot: <AboutProbe />,
        }).props}
      />,
    );
    expect(container.querySelector("[data-about-probe]")).not.toBeNull();
    expect(container.querySelector("[data-about-probe]")?.closest('[role="tabpanel"]')).toHaveAttribute(
      "hidden",
    );
  });

  it("通用分组图片保留期限 Select 支持 7 天 / 30 天 / 90 天 / 永久保留并即时保存", async () => {
    const user = userEvent.setup({ delay: null });
    const onSet = vi.fn(async (days: number) => ({ ...baseStatus, attachmentRetentionDays: days }));
    const { container, unmount } = renderSettings();
    expect(container.querySelector("select")).toBeNull();
    expect(within(screen.getByRole("tabpanel", { name: "通用" })).getByRole("combobox", { name: "图片保留期限" })).toHaveTextContent("30 天");
    unmount();

    render(
      <AttachmentRetentionGroup
        isDesktop
        runtimeStatus={baseStatus}
        runtimeLoading={false}
        onSetAttachmentRetentionDays={onSet}
      />,
    );
    const combobox = screen.getByRole("combobox", { name: "图片保留期限" });
    await user.click(combobox);
    const listbox = screen.getByRole("listbox", { name: "图片保留期限" });
    expect(within(listbox).getByRole("option", { name: "7 天" })).toBeInTheDocument();
    expect(within(listbox).getByRole("option", { name: "90 天" })).toBeInTheDocument();
    await user.click(within(listbox).getByRole("option", { name: "永久保留" }));

    expect(onSet).toHaveBeenCalledWith(0);
    await waitFor(() => expect(combobox).toHaveTextContent("永久保留"));
  });
});
