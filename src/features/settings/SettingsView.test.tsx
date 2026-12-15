import { fireEvent, screen, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { describe, expect, it, vi } from "vitest";

import type { PromptAssetsSnapshotDto } from "@/types/ipc-prompts";
import type { TerminalShellsDto } from "@/types/ipc-terminal";

import type { ImportSkillOutcome, PromptAssetsController } from "./prompts/use-prompt-assets";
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

const viewProps = (overrides: Parameters<typeof buildSettingsProps>[0]) =>
  buildSettingsProps({ isDesktop: true, runtimeStatus: baseStatus, securityPolicy: basePolicy, aboutSlot: null, ...overrides }).props;

function makeMockPromptsController(snapshot: PromptAssetsSnapshotDto): PromptAssetsController {
  return {
    snapshot,
    loading: false,
    loadError: null,
    pending: false,
    errors: { settings: null, profile: null, preset: null, rule: null, skill: null, template: null, dir: null },
    clearError: vi.fn(),
    refresh: vi.fn(async () => {}),
    updateSettings: vi.fn(async () => true),
    saveAsset: vi.fn(async () => true),
    deleteAsset: vi.fn(async () => true),
    importSkill: vi.fn(async (): Promise<ImportSkillOutcome> => ({
      ok: false,
      conflict: false,
      error: { code: "INVALID_INPUT", message: "mock", retryable: false },
    })),
    openDir: vi.fn(async () => {}),
    notifyAssetsChanged: vi.fn(async () => {}),
  };
}

describe("SettingsView 导航、搜索、通用配置与懒挂载", () => {
  it("独立导航含 5 个分类 Tab，支持外观切换、跨分类搜索、键盘导航与草稿保留", async () => {
    const user = userEvent.setup({ delay: null });
    const { onThemeChange, onBack } = renderSettings();

    const nav = screen.getByRole("navigation", { name: "设置导航" });
    expect(within(nav).getByRole("tab", { name: "通用" })).toHaveAttribute("aria-selected", "true");
    for (const tab of ["模型广场", "指令与技能", "安全与权限", "关于"]) {
      expect(within(nav).getByRole("tab", { name: tab })).toBeInTheDocument();
    }

    const darkRadio = within(screen.getByRole("radiogroup", { name: "主题外观" })).getByRole("radio", { name: "深色" });
    await user.click(darkRadio);
    expect(onThemeChange).toHaveBeenCalledWith("dark");
    darkRadio.focus();
    await user.keyboard("{ArrowLeft}");
    expect(onThemeChange).toHaveBeenLastCalledWith("light");

    await user.click(within(nav).getByRole("tab", { name: "关于" }));
    expect(screen.getByText("版本槽位内容")).toBeVisible();

    await user.click(within(nav).getByRole("tab", { name: "模型广场" }));
    expect(screen.getByRole("article", { name: "Anthropic 官方" })).toBeVisible();
    expect(screen.getByRole("article", { name: "OpenAI Chat 网关" })).toBeVisible();
    expect(screen.getByRole("region", { name: "模型测试" })).toBeVisible();

    const searchInput = screen.getByRole("searchbox", { name: "搜索设置" });
    await pasteInto(user, searchInput, "深色");
    await user.click(within(screen.getByRole("radiogroup", { name: "主题外观" })).getByRole("radio", { name: "深色" }));
    expect(onThemeChange).toHaveBeenLastCalledWith("dark");

    await user.clear(searchInput);
    await pasteInto(user, searchInput, "deepseek");
    expect(screen.getByRole("article", { name: "OpenAI Chat 网关" })).toBeVisible();
    expect(screen.queryByRole("radiogroup", { name: "主题外观" })).not.toBeInTheDocument();

    await user.click(screen.getByRole("button", { name: "进入模型广场分类" }));
    expect(searchInput).toHaveValue("");
    expect(screen.getByRole("heading", { level: 1, name: "模型广场" })).toBeInTheDocument();

    await user.click(screen.getByRole("tab", { name: "通用" }));
    await user.click(screen.getByRole("switch", { name: "不限" }));
    await pasteInto(user, screen.getByLabelText("单轮步数上限"), "35");
    await user.click(screen.getByRole("tab", { name: "安全与权限" }));
    await user.click(screen.getByRole("tab", { name: "通用" }));
    expect(screen.getByLabelText("单轮步数上限")).toHaveValue("35");

    await pasteInto(user, searchInput, "不存在的设置项xyz");
    expect(screen.getByRole("heading", { level: 2, name: "未找到匹配的设置项" })).toBeVisible();
    await user.click(screen.getByRole("button", { name: "清除搜索" }));
    expect(screen.getByRole("heading", { level: 1, name: "通用" })).toBeInTheDocument();

    const securityTab = screen.getByRole("tab", { name: "安全与权限" });
    securityTab.focus();
    await user.keyboard("{ArrowDown}");
    expect(screen.getByRole("tab", { name: "关于" })).toHaveFocus();
    await user.keyboard("{Home}");
    expect(screen.getByRole("tab", { name: "通用" })).toHaveFocus();

    await user.click(screen.getByRole("button", { name: "返回对话" }));
    expect(onBack).toHaveBeenCalledOnce();
  });

  it("桌面端加载中/读取失败及浏览器预览模式均禁用写操作，多平台顶栏均提供返回入口", async () => {
    const user = userEvent.setup({ delay: null });
    const { rerender } = renderSettings({
      initialTab: "providers",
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
    expect(within(screen.getByRole("radiogroup", { name: "新会话默认权限模式" })).getByRole("radio", { name: "仅查看" })).toBeDisabled();

    rerender(
      <SettingsView
        {...viewProps({
          runtimeStatus: null,
          runtimeError: { code: "STORAGE_ERROR", message: "connection.json 权限不足", retryable: false },
          securityPolicy: null,
          securityPolicyError: { code: "STORAGE_ERROR", message: "policy.json 权限不足", retryable: false },
        })}
      />,
    );
    expect(screen.getByRole("alert")).toHaveTextContent("无法读取安全策略：policy.json 权限不足");
    await user.click(screen.getByRole("tab", { name: "模型广场" }));
    expect(screen.getByRole("alert")).toHaveTextContent("无法读取服务商配置：connection.json 权限不足");

    rerender(<SettingsView {...viewProps({ isDesktop: false, runtimeStatus: null, securityPolicy: null })} />);
    expect(screen.queryByRole("alert")).toBeNull();
    expect(screen.getByRole("button", { name: "添加服务商" })).toBeDisabled();
    await user.click(screen.getByRole("tab", { name: "安全与权限" }));
    expect(within(screen.getByRole("radiogroup", { name: "新会话默认权限模式" })).getByRole("radio", { name: "仅查看" })).toBeDisabled();

    for (const platform of ["macos", "windows"] as const) {
      rerender(<SettingsView {...viewProps({ platform })} />);
      expect(screen.getAllByRole("banner").some((b) => within(b).queryByRole("button", { name: "返回对话" }) !== null)).toBe(true);
    }
  });

  it("通用 Tab 单轮步数上限支持校验、保存、搜索保留草稿、失败回滚与外部同步", async () => {
    const user = userEvent.setup({ delay: null });
    const onSetMaxSteps = vi.fn().mockResolvedValue(undefined);
    const { rerender } = renderSettings({ initialTab: "general", onSetMaxSteps, aboutSlot: null });

    const unlimitedSwitch = screen.getByRole("switch", { name: "不限" });
    expect(unlimitedSwitch).toHaveAttribute("aria-checked", "true");
    await user.click(unlimitedSwitch);
    const stepsInput = screen.getByLabelText("单轮步数上限");
    const saveBtn = screen.getByRole("button", { name: "保存" });

    for (const invalid of ["0", "12.5"]) {
      await user.clear(stepsInput);
      await pasteInto(user, stepsInput, invalid);
      await user.click(saveBtn);
      expect(screen.getByRole("alert")).toBeVisible();
      expect(onSetMaxSteps).not.toHaveBeenCalled();
    }

    await user.clear(stepsInput);
    await pasteInto(user, stepsInput, "25");
    fireEvent.keyDown(stepsInput, { key: "Enter", isComposing: true });
    expect(onSetMaxSteps).not.toHaveBeenCalled();
    await user.click(saveBtn);
    expect(onSetMaxSteps).toHaveBeenCalledWith(25);
    expect(screen.getByRole("status")).toHaveTextContent("已保存为 25 步");

    // 失败回滚 + 搜索隐退期间草稿保活 + 外部更新同步
    rerender(<SettingsView {...viewProps({ initialTab: "general", runtimeStatus: { ...baseStatus, maxSteps: 40 }, onSetMaxSteps })} />);
    expect(screen.getByLabelText("单轮步数上限")).toHaveValue("40");

    onSetMaxSteps.mockRejectedValueOnce({ code: "STORAGE_ERROR", message: "步数保存失败", retryable: false });
    await user.clear(screen.getByLabelText("单轮步数上限"));
    await pasteInto(user, screen.getByLabelText("单轮步数上限"), "60");
    await user.click(screen.getByRole("button", { name: "保存" }));
    expect(await screen.findByRole("alert")).toHaveTextContent("步数保存失败");

    onSetMaxSteps.mockRejectedValueOnce({ code: "STORAGE_ERROR", message: "写入失败", retryable: false });
    await user.click(screen.getByRole("switch", { name: "不限" }));
    expect(await screen.findByRole("alert")).toHaveTextContent("写入失败");
    expect(screen.getByRole("switch", { name: "不限" })).toHaveAttribute("aria-checked", "false");

    const searchInput = screen.getByRole("searchbox", { name: "搜索设置" });
    await pasteInto(user, searchInput, "外观");
    await user.clear(searchInput);
    expect(screen.getByLabelText("单轮步数上限")).toHaveValue("60");

    rerender(<SettingsView {...viewProps({ initialTab: "general", runtimeStatus: { ...baseStatus, maxSteps: 120 }, onSetMaxSteps })} />);
    expect(screen.getByLabelText("单轮步数上限")).toHaveValue("120");
  });

  it("通用 Tab 受控终端 shell 隐藏不可用项、保存失败回滚、清除失效偏好与禁用态", async () => {
    const user = userEvent.setup({ delay: null });
    const initialShells: TerminalShellsDto = {
      ...baseTerminalShells,
      options: baseTerminalShells.options.map((opt) => (opt.id === "gitBash" ? { ...opt, available: false, path: null } : opt)),
    };
    const ps51Option = initialShells.options.find((opt) => opt.id === "windowsPowerShell") ?? null;
    const onSetTerminalShell = vi
      .fn()
      .mockResolvedValueOnce({ ...initialShells, selected: "windowsPowerShell", effective: ps51Option, selectedUnavailable: false })
      .mockRejectedValueOnce({ code: "INVALID_INPUT", message: "未检测到 pwsh", retryable: false })
      .mockResolvedValueOnce({ ...initialShells, selected: null, effective: ps51Option, selectedUnavailable: false });

    const { rerender } = renderSettings({ initialTab: "general", terminalShells: initialShells, onSetTerminalShell, aboutSlot: null });
    const trigger = screen.getByRole("combobox", { name: "终端 shell" });
    await user.click(trigger);
    const listbox = screen.getByRole("listbox");
    expect(within(listbox).queryByRole("option", { name: /Git Bash/ })).toBeNull();
    await user.click(within(listbox).getByRole("option", { name: "Windows PowerShell 5.1" }));
    expect(onSetTerminalShell).toHaveBeenCalledWith("windowsPowerShell");
    expect(trigger).toHaveTextContent("Windows PowerShell 5.1");

    await pickCustomSelectOption(user, "终端 shell", "PowerShell 7");
    expect(await screen.findByRole("alert")).toHaveTextContent("未检测到 pwsh");
    expect(trigger).toHaveTextContent("Windows PowerShell 5.1");

    // 失效偏好回退 + 点选自动恢复 + 全不可用 + 非桌面禁用
    rerender(
      <SettingsView
        {...viewProps({
          initialTab: "general",
          terminalShells: { ...initialShells, selected: "gitBash", selectedUnavailable: true },
          onSetTerminalShell,
        })}
      />,
    );
    expect(screen.getByRole("status")).toHaveTextContent("Git Bash");
    await pickCustomSelectOption(user, "终端 shell", "自动（PowerShell 7）");
    expect(onSetTerminalShell).toHaveBeenLastCalledWith(null);
    expect(screen.queryByRole("status")).toBeNull();

    rerender(<SettingsView {...viewProps({ isDesktop: false, initialTab: "general", runtimeStatus: null, securityPolicy: null, terminalShells: null })} />);
    expect(screen.getByRole("combobox", { name: "终端 shell" })).toBeDisabled();
  });

  it("通用 Tab 上下文压缩支持阈值校验、回车保存、开关回滚、搜索隔离与外部同步", async () => {
    const user = userEvent.setup({ delay: null });
    const onSetCompactionSettings = vi.fn(
      async (input: { autoCompactEnabled: boolean; autoCompactThresholdPercent: number }) => ({
        ...baseStatus,
        ...input,
      }),
    );
    const { rerender } = renderSettings({ initialTab: "general", onSetCompactionSettings, aboutSlot: null });

    const autoSwitch = screen.getByRole("switch", { name: "自动压缩上下文" });
    const thresholdInput = screen.getByLabelText("自动压缩触发阈值");
    for (const invalid of ["49", "86"]) {
      await user.clear(thresholdInput);
      await pasteInto(user, thresholdInput, invalid);
      await user.click(screen.getByRole("button", { name: "保存阈值" }));
      expect(screen.getByRole("alert")).toBeVisible();
      expect(onSetCompactionSettings).not.toHaveBeenCalled();
    }

    await user.clear(thresholdInput);
    await pasteInto(user, thresholdInput, "60");
    await user.keyboard("{Enter}");
    expect(onSetCompactionSettings).toHaveBeenLastCalledWith({ autoCompactEnabled: true, autoCompactThresholdPercent: 60 });

    onSetCompactionSettings.mockRejectedValueOnce({ code: "STORAGE_ERROR", message: "写入 settings.json 失败", retryable: false });
    await user.click(autoSwitch);
    expect(await screen.findByRole("alert")).toHaveTextContent("写入 settings.json 失败");
    expect(autoSwitch).toHaveAttribute("aria-checked", "true");

    rerender(<SettingsView {...viewProps({ initialTab: "general", runtimeStatus: { ...baseStatus, autoCompactThresholdPercent: 70 } })} />);
    expect(screen.getByLabelText("自动压缩触发阈值")).toHaveValue("70");
    await pasteInto(user, screen.getByRole("searchbox", { name: "搜索设置" }), "上下文压缩");
    expect(screen.queryByRole("radiogroup", { name: "主题外观" })).not.toBeInTheDocument();

    await user.clear(screen.getByRole("searchbox", { name: "搜索设置" }));
    rerender(<SettingsView {...viewProps({ isDesktop: false, initialTab: "general", runtimeStatus: null, securityPolicy: null })} />);
    expect(screen.getByRole("switch", { name: "自动压缩上下文" })).toBeDisabled();
    expect(screen.getByLabelText("自动压缩触发阈值")).toBeDisabled();
  });

  it("5 个分类 Tab 按需懒挂并离页保活草稿与子视图状态", async () => {
    const user = userEvent.setup({ delay: null });
    let aboutMountCount = 0;
    function AboutProbe() {
      aboutMountCount += 1;
      return <section aria-label="关于探针">关于探针内容</section>;
    }
    const promptSnapshot: PromptAssetsSnapshotDto = {
      workspaceTrusted: false,
      settings: { defaultPresetId: "code-assistant", externalInstructionsEnabled: true, extendedPromptCacheTtl: false },
      presets: [{ id: "code-assistant", name: "代码助手", description: "默认代码协作助手", scope: "builtin", readonly: true, enabled: true, body: "Builtin" }],
      rules: [],
      skills: [],
      templates: [],
      diagnostics: [],
    };
    const promptsController = makeMockPromptsController(promptSnapshot);
    const { rerender } = renderSettings({
      initialTab: "general",
      prompts: promptsController,
      aboutSlot: <AboutProbe />,
    });

    expect(screen.queryByRole("region", { name: "模型测试", hidden: true })).toBeNull();
    expect(screen.queryByRole("button", { name: "添加服务商", hidden: true })).toBeNull();
    expect(screen.queryByRole("radiogroup", { name: "指令与技能视图", hidden: true })).toBeNull();
    expect(screen.queryByRole("radiogroup", { name: "新会话默认权限模式", hidden: true })).toBeNull();
    expect(screen.queryByRole("region", { name: "关于探针", hidden: true })).toBeNull();
    expect(aboutMountCount).toBe(0);

    await user.click(screen.getByRole("tab", { name: "指令与技能" }));
    await user.click(screen.getByRole("radio", { name: "规则" }));
    expect(screen.getByRole("radio", { name: "规则" })).toHaveAttribute("aria-checked", "true");

    const searchInput = screen.getByRole("searchbox", { name: "搜索设置" });
    await pasteInto(user, searchInput, "敏感文件保护");
    await pasteInto(user, screen.getByLabelText("新增敏感文件保护路径"), "**/*.draft-secret");
    expect(aboutMountCount).toBe(0);

    await user.clear(searchInput);
    await user.click(screen.getByRole("tab", { name: "指令与技能" }));
    expect(screen.getByRole("radio", { name: "规则" })).toHaveAttribute("aria-checked", "true");

    await user.click(screen.getByRole("tab", { name: "安全与权限" }));
    expect(screen.getByLabelText("新增敏感文件保护路径")).toHaveValue("**/*.draft-secret");

    rerender(<SettingsView {...viewProps({ activeTab: "about", prompts: promptsController, aboutSlot: <AboutProbe /> })} />);
    expect(screen.getByRole("region", { name: "关于探针" })).toBeVisible();
    expect(aboutMountCount).toBeGreaterThanOrEqual(1);

    rerender(<SettingsView {...viewProps({ activeTab: "general", prompts: promptsController, aboutSlot: <AboutProbe /> })} />);
    const keptProbe = screen.getByRole("region", { name: "关于探针", hidden: true });
    expect(keptProbe.closest('[role="tabpanel"]')).toHaveAttribute("hidden");
  });

  it("侧栏搜索跨分类命中「指令与技能」动态预设与规则并过滤子视图，点击查看全部直达对应子视图", async () => {
    const user = userEvent.setup({ delay: null });
    const promptSnapshot: PromptAssetsSnapshotDto = {
      workspaceTrusted: false,
      settings: { defaultPresetId: "code-assistant", externalInstructionsEnabled: true, extendedPromptCacheTtl: false },
      presets: [
        { id: "code-assistant", name: "代码助手", description: "默认代码协作助手", scope: "builtin", readonly: true, enabled: true, body: "Builtin" },
        { id: "arch-advisor", name: "架构顾问", description: "边界审视", scope: "global", readonly: false, enabled: true, body: "Focus on layering" },
      ],
      rules: [
        { id: "rust-strict", title: "Rust 错误规范", description: "禁 unwrap", enabled: true, scope: "global", readonly: false, sourcePath: "rules/rust-strict.md", paths: [], body: "No unwrap" },
      ],
      skills: [
        { id: "repo-audit", name: "repo-audit", displayName: "仓库安全审计", description: "检查敏感路径与权限", scope: "global", readonly: false, sourcePath: "skills/repo-audit/SKILL.md", domains: ["security"], invocation: "manual_only", requiredTools: [], missingTools: [], contextMode: "inline" },
      ],
      templates: [
        { id: "quick-review", title: "快速代码审查", description: "聚焦边界条件", scope: "global", readonly: false, sourcePath: "templates/quick-review.md", args: [], body: "Review {{input}}" },
      ],
      diagnostics: [],
    };
    const promptsController = makeMockPromptsController(promptSnapshot);
    renderSettings({ initialTab: "general", prompts: promptsController, aboutSlot: null });

    const searchInput = screen.getByRole("searchbox", { name: "搜索设置" });
    await pasteInto(user, searchInput, "Rust 错误规范");

    expect(screen.getByRole("button", { name: "进入指令与技能分类" })).toBeVisible();
    expect(screen.queryByRole("radiogroup", { name: "指令与技能视图" })).toBeNull();
    expect(screen.getByText("Rust 错误规范")).toBeVisible();
    expect(screen.queryByText("全局设置")).toBeNull();

    await user.click(screen.getByRole("button", { name: "进入指令与技能分类" }));
    expect(searchInput).toHaveValue("");
    expect(screen.getByRole("tab", { name: "指令与技能" })).toHaveAttribute("aria-selected", "true");
    expect(screen.getByRole("radio", { name: "规则" })).toHaveAttribute("aria-checked", "true");

    await pasteInto(user, searchInput, "仓库安全审计");
    expect(screen.getByText("仓库安全审计")).toBeVisible();
    await user.click(screen.getByRole("button", { name: "进入指令与技能分类" }));
    expect(screen.getByRole("radio", { name: "技能" })).toHaveAttribute("aria-checked", "true");

    await pasteInto(user, searchInput, "快速代码审查");
    expect(screen.getByText("快速代码审查")).toBeVisible();
    await user.click(screen.getByRole("button", { name: "进入指令与技能分类" }));
    expect(screen.getByRole("radio", { name: "快捷模板" })).toHaveAttribute("aria-checked", "true");

    await pasteInto(user, searchInput, "架构顾问");
    expect(screen.getByText("全局设置")).toBeVisible();
    expect(screen.queryByText("Rust 错误规范")).toBeNull();

    await user.click(screen.getByRole("button", { name: "进入指令与技能分类" }));
    expect(screen.getByRole("radio", { name: "预设与画像" })).toHaveAttribute("aria-checked", "true");

    await pasteInto(user, searchInput, "延长缓存保留");
    expect(screen.getByRole("switch", { name: "延长缓存保留" })).toBeVisible();
    expect(screen.queryByText("Rust 错误规范")).toBeNull();
  });
});
