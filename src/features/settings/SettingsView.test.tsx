import { render, screen, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { describe, expect, it, vi } from "vitest";

import type {
  RuntimeStatusDto,
  SaveProviderProfileInput,
  SaveSecurityPolicyInput,
  SecurityPolicyDto,
  SyncProviderModelsInput,
} from "@/types/chat";

import { SettingsView } from "./SettingsView";

const baseStatus: RuntimeStatusDto = {
  platform: "windows",
  activeProfileId: "ant-main",
  activeModel: "claude-sonnet-4-5",
  profiles: [
    {
      id: "ant-main",
      name: "Anthropic 官方",
      protocol: "anthropic_messages",
      baseUrl: "https://api.anthropic.com",
      anthropic: { authMode: "api_key" },
      syncedModels: ["claude-sonnet-4-5", "claude-3-7-sonnet"],
      customModels: ["claude-custom-preview"],
      apiKeyConfigured: true,
    },
    {
      id: "ant-relay",
      name: "Anthropic 公司中转",
      protocol: "anthropic_messages",
      baseUrl: "https://relay.example.com",
      anthropic: { authMode: "bearer" },
      syncedModels: ["claude-sonnet-4-5"],
      customModels: [],
      apiKeyConfigured: false,
    },
    {
      id: "chat-gateway",
      name: "OpenAI Chat 网关",
      protocol: "openai_chat_completions",
      baseUrl: "https://chat-gw.example.com",
      openaiChat: {
        systemRole: "system",
        maxTokensParam: "max_tokens",
        includeUsage: true,
      },
      syncedModels: ["deepseek-chat"],
      customModels: [],
      apiKeyConfigured: true,
    },
  ],
};

const basePolicy: SecurityPolicyDto = {
  builtinDefaults: {
    fileRead: "allow",
    fileList: "allow",
    fileWrite: "ask",
    fileEdit: "ask",
    terminalExec: "ask",
  },
  customRules: [
    {
      id: "rule-git-status",
      effect: "allow",
      toolName: "terminal_exec",
      workspaceBoundary: "any",
      commandPattern: "git status*",
      reason: "允许只读 git status",
    },
  ],
  deniedPathPatterns: ["**/.env", "**/.env.*", "**/*.pem"],
  defaultDeniedPathPatterns: [
    "**/.env",
    "**/.env.*",
    "**/secrets/**",
    "secrets/**",
    "**/*.pem",
    "**/*.key",
    "**/*.p12",
    "**/*.pfx",
    "**/.git/credentials",
  ],
  enableHighRiskCommandBaseline: true,
};

async function pickCustomSelectOption(
  user: ReturnType<typeof userEvent.setup>,
  label: string,
  optionLabel: string,
) {
  const trigger = screen.getByRole("combobox", { name: label });
  await user.click(trigger);
  const listbox = screen.getByRole("listbox");
  await user.click(within(listbox).getByRole("option", { name: optionLabel }));
}

function renderSettings(overrides?: Partial<React.ComponentProps<typeof SettingsView>>) {
  const onThemeChange = overrides?.onThemeChange ?? vi.fn();
  const onSaveProfile = overrides?.onSaveProfile ?? vi.fn().mockResolvedValue(undefined);
  const onDeleteProfile = overrides?.onDeleteProfile ?? vi.fn().mockResolvedValue(undefined);
  const onSyncModels =
    overrides?.onSyncModels ??
    vi.fn().mockResolvedValue({ models: ["claude-sonnet-4-5", "claude-opus-4-1"] });
  const onSelectActiveModel =
    overrides?.onSelectActiveModel ?? vi.fn().mockResolvedValue(undefined);
  const onSaveSecurityPolicy =
    overrides?.onSaveSecurityPolicy ?? vi.fn().mockResolvedValue(undefined);
  const onBack = overrides?.onBack ?? vi.fn();

  const result = render(
    <SettingsView
      theme={overrides?.theme ?? "system"}
      onThemeChange={onThemeChange}
      isDesktop={overrides?.isDesktop ?? true}
      platform={overrides?.platform ?? "windows"}
      {...(overrides?.activeTab !== undefined ? { activeTab: overrides.activeTab } : {})}
      {...(overrides?.initialTab !== undefined ? { initialTab: overrides.initialTab } : {})}
      {...(overrides?.onTabChange !== undefined ? { onTabChange: overrides.onTabChange } : {})}
      onBack={onBack}
      runtimeStatus={
        overrides && "runtimeStatus" in overrides ? (overrides.runtimeStatus ?? null) : baseStatus
      }
      runtimeLoading={overrides?.runtimeLoading ?? false}
      runtimeError={overrides?.runtimeError ?? null}
      securityPolicy={
        overrides && "securityPolicy" in overrides ? (overrides.securityPolicy ?? null) : basePolicy
      }
      securityPolicyLoading={overrides?.securityPolicyLoading ?? false}
      securityPolicyError={overrides?.securityPolicyError ?? null}
      onSaveProfile={onSaveProfile}
      onDeleteProfile={onDeleteProfile}
      onSyncModels={onSyncModels}
      onSelectActiveModel={onSelectActiveModel}
      onSaveSecurityPolicy={onSaveSecurityPolicy}
      aboutSlot={overrides && "aboutSlot" in overrides ? overrides.aboutSlot : <p>版本槽位内容</p>}
    />,
  );

  return {
    ...result,
    onThemeChange,
    onSaveProfile,
    onDeleteProfile,
    onSyncModels,
    onSelectActiveModel,
    onSaveSecurityPolicy,
    onBack,
  };
}

describe("SettingsView 独立多 Tab、搜索、多协议连接配置与持久化安全策略", () => {
  it("独立导航含返回图标与 4 个分类 Tab，支持自定义 Select 切换外观、多配置列表启用与关于 slot", async () => {
    const user = userEvent.setup();
    const { onThemeChange, onSelectActiveModel, onBack } = renderSettings();

    const nav = screen.getByRole("navigation", { name: "设置导航" });
    expect(within(nav).getByRole("tab", { name: "通用" })).toHaveAttribute("aria-selected", "true");
    expect(within(nav).getByRole("tab", { name: "模型与连接" })).toBeInTheDocument();
    expect(within(nav).getByRole("tab", { name: "安全与权限" })).toBeInTheDocument();
    expect(within(nav).getByRole("tab", { name: "关于" })).toBeInTheDocument();

    // 默认落在“通用”Tab，通过自定义 Select 切换外观。
    expect(screen.getByRole("heading", { level: 1, name: "通用" })).toBeInTheDocument();
    await pickCustomSelectOption(user, "主题外观", "深色");
    expect(onThemeChange).toHaveBeenCalledWith("dark");

    // 切到“关于”Tab 验证 slot 内容可见。
    await user.click(within(nav).getByRole("tab", { name: "关于" }));
    expect(screen.getByRole("heading", { level: 1, name: "关于" })).toBeInTheDocument();
    expect(screen.getByText("版本槽位内容")).toBeVisible();

    // 切到“模型与连接”Tab，校验同协议多配置与启用操作。
    await user.click(within(nav).getByRole("tab", { name: "模型与连接" }));
    expect(screen.getByRole("heading", { level: 1, name: "模型与连接" })).toBeInTheDocument();
    expect(screen.getByText("Anthropic 官方")).toBeVisible();
    expect(screen.getByText("Anthropic 公司中转")).toBeVisible();
    expect(screen.getByText("OpenAI Chat 网关")).toBeVisible();

    const activateButtons = screen.getAllByRole("button", { name: "启用" });
    expect(activateButtons.length).toBeGreaterThanOrEqual(2);
    await user.click(activateButtons[0] as HTMLElement);
    expect(onSelectActiveModel).toHaveBeenCalledWith("ant-relay", "claude-sonnet-4-5");

    // 点击左栏返回图标按钮触发 onBack。
    await user.click(within(nav).getByRole("button", { name: "返回对话" }));
    expect(onBack).toHaveBeenCalledOnce();
  });

  it("支持跨分类实时搜索设置项、直接交互、空结果态与键盘方向键切 Tab，切 Tab 保留未保存草稿", async () => {
    const user = userEvent.setup();
    const { onThemeChange } = renderSettings();

    const searchInput = screen.getByRole("searchbox", { name: "搜索设置" });

    // 搜索“深色”跨分类直达通用外观并可直接在搜索结果里修改主题。
    await user.type(searchInput, "深色");
    expect(screen.getByRole("heading", { level: 1, name: "搜索结果" })).toBeInTheDocument();
    expect(screen.getByRole("combobox", { name: "主题外观" })).toBeVisible();
    await pickCustomSelectOption(user, "主题外观", "浅色");
    expect(onThemeChange).toHaveBeenCalledWith("light");

    // 搜索空态提示词“禁用路径”与“强制开启”均须精准命中对应真实分组，不得误空。
    await user.clear(searchInput);
    await user.type(searchInput, "禁用路径");
    expect(screen.getByText("敏感路径禁用模式")).toBeVisible();
    expect(screen.getByLabelText("新增禁用路径")).toBeVisible();

    await user.clear(searchInput);
    await user.type(searchInput, "强制开启");
    expect(screen.getByText("高危命令拒绝基线")).toBeVisible();

    // 搜索模型名“deepseek”命中 OpenAI Chat 网关配置，不暴露不匹配分类。
    await user.clear(searchInput);
    await user.type(searchInput, "deepseek");
    expect(screen.getByText("OpenAI Chat 网关")).toBeVisible();
    expect(screen.queryByRole("combobox", { name: "主题外观" })).not.toBeInTheDocument();

    // 点击“查看全部”退出搜索并跳入“模型与连接”分类。
    await user.click(screen.getByRole("button", { name: "进入模型与连接分类" }));
    expect(searchInput).toHaveValue("");
    expect(screen.getByRole("heading", { level: 1, name: "模型与连接" })).toBeInTheDocument();

    // 在安全与权限修改一项默认权限不保存，切换 Tab 后返回仍保留未保存草稿。
    await user.click(screen.getByRole("tab", { name: "安全与权限" }));
    await pickCustomSelectOption(user, "写入文件（file_write）", "允许（工作区内）");
    expect(screen.getByRole("combobox", { name: "写入文件（file_write）" })).toHaveTextContent(
      "允许（工作区内）",
    );
    await user.click(screen.getByRole("tab", { name: "通用" }));
    await user.click(screen.getByRole("tab", { name: "安全与权限" }));
    expect(screen.getByRole("combobox", { name: "写入文件（file_write）" })).toHaveTextContent(
      "允许（工作区内）",
    );

    // 搜索不存在关键词展示空态与清除搜索按钮。
    await user.type(searchInput, "不存在的设置项xyz");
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

  it("编辑配置：留空 API 密钥不传 apiKey、传新密钥保存后清空密码框、报错保留钥匙串状态、清除密钥仅传 clearApiKey 并支持删除", async () => {
    const user = userEvent.setup();
    const submitted: SaveProviderProfileInput[] = [];
    const onSaveProfile = vi.fn(async (input: SaveProviderProfileInput) => {
      submitted.push(input);
    });
    const onDeleteProfile = vi.fn().mockResolvedValue(undefined);

    renderSettings({ initialTab: "providers", onSaveProfile, onDeleteProfile, aboutSlot: null });

    // 打开首个配置（Anthropic 官方）的编辑表单。
    await user.click(screen.getByRole("button", { name: "编辑 Anthropic 官方" }));

    await user.click(screen.getByRole("button", { name: "保存配置" }));
    expect(submitted).toHaveLength(1);
    expect("apiKey" in (submitted[0] ?? {})).toBe(false);
    expect(submitted[0]?.id).toBe("ant-main");

    const keyInput = screen.getByLabelText("API 密钥") as HTMLInputElement;
    await user.type(keyInput, "sk-ant-new-secret-999");
    await user.click(screen.getByRole("button", { name: "保存配置" }));

    expect(submitted[1]?.apiKey).toBe("sk-ant-new-secret-999");
    expect(keyInput.value).toBe("");
    expect(screen.getByRole("status")).toHaveTextContent("连接配置已保存");

    // 点击“清除密钥”仅传 clearApiKey 而不传 apiKey。
    await user.click(screen.getByRole("button", { name: "清除密钥" }));
    expect(submitted[2]).toMatchObject({
      id: "ant-main",
      clearApiKey: true,
    });
    expect("apiKey" in (submitted[2] ?? {})).toBe(false);

    // 报错时展示 role=alert 且不破坏既有钥匙串状态文本。
    onSaveProfile.mockRejectedValueOnce({
      code: "INVALID_INPUT",
      message: "baseUrl 仅允许 http:// 或 https:// 协议",
      retryable: false,
    });
    const urlInput = screen.getByLabelText("Base URL");
    await user.clear(urlInput);
    await user.type(urlInput, "file:///etc/passwd");
    await user.click(screen.getByRole("button", { name: "保存配置" }));

    const alert = await screen.findByRole("alert");
    expect(alert).toHaveTextContent("baseUrl 仅允许 http:// 或 https:// 协议");
    expect(alert).toHaveClass("bg-danger-soft", "text-danger", "text-ui", "rounded-sm");
    expect(screen.getByText("已存入系统钥匙串")).toBeInTheDocument();

    // 删除第二个配置触发 onDeleteProfile。
    await user.click(screen.getByRole("button", { name: "删除连接配置 Anthropic 公司中转" }));
    expect(onDeleteProfile).toHaveBeenCalledWith("ant-relay");
  });

  it("支持新增三协议配置、同步 /v1/models 保留自定义模型、手动增删与关键字筛选", async () => {
    const user = userEvent.setup();
    const syncedInputs: SyncProviderModelsInput[] = [];
    const savedInputs: SaveProviderProfileInput[] = [];
    const onSyncModels = vi.fn(async (input: SyncProviderModelsInput) => {
      syncedInputs.push(input);
      return { models: ["gpt-5", "gpt-5-mini"] };
    });
    const onSaveProfile = vi.fn(async (input: SaveProviderProfileInput) => {
      savedInputs.push(input);
    });

    renderSettings({ initialTab: "providers", onSyncModels, onSaveProfile, aboutSlot: null });

    await user.click(screen.getByRole("button", { name: "新增配置" }));
    await user.type(screen.getByLabelText("配置名称"), "OpenAI Chat 备用");
    await pickCustomSelectOption(user, "协议类型", "OpenAI Chat Completions");

    // 切到 OpenAI Chat 后出现协议专属自定义 Select 选项。
    expect(screen.getByRole("combobox", { name: "系统提示词角色" })).toBeVisible();
    expect(screen.getByRole("combobox", { name: "输出上限字段" })).toBeVisible();
    expect(screen.getByRole("combobox", { name: "流式用量统计" })).toBeVisible();

    // 切到 OpenAI Responses 后展示无状态提示。
    await pickCustomSelectOption(user, "协议类型", "OpenAI Responses");
    expect(screen.getByText("无状态")).toBeVisible();

    // 先手动添加一个自定义模型，再执行 /v1/models 同步，确认自定义模型不被覆盖。
    await user.type(screen.getByLabelText("手动添加模型"), "my-custom-o4");
    await user.click(screen.getByRole("button", { name: "添加" }));
    await user.type(screen.getByLabelText("API 密钥"), "sk-openai-temp-key");
    await user.click(screen.getByRole("button", { name: "同步模型" }));

    expect(syncedInputs).toHaveLength(1);
    expect(syncedInputs[0]).toMatchObject({
      protocol: "openai_responses",
      baseUrl: "https://api.openai.com",
      apiKey: "sk-openai-temp-key",
    });

    const modelList = screen.getByRole("list", { name: "模型列表" });
    expect(within(modelList).getByText("gpt-5")).toBeInTheDocument();
    expect(within(modelList).getByText("gpt-5-mini")).toBeInTheDocument();
    expect(within(modelList).getByText("my-custom-o4")).toBeInTheDocument();

    // 关键字筛选仅展示匹配项，在筛选框按 Enter 不得意外提交外层配置表单，清空后恢复。
    const filterInput = screen.getByLabelText("筛选可用模型");
    await user.type(filterInput, "custom{enter}");
    expect(savedInputs).toHaveLength(0);
    expect(within(modelList).queryByText("gpt-5")).toBeNull();
    expect(within(modelList).getByText("my-custom-o4")).toBeInTheDocument();
    await user.clear(filterInput);

    // 移除一个同步模型后保存，校验 syncedModels 与 customModels 分离提交。
    await user.click(screen.getByRole("button", { name: "移除模型 gpt-5-mini" }));
    await user.click(screen.getByRole("button", { name: "保存配置" }));
    expect(savedInputs).toHaveLength(1);
    expect(savedInputs[0]).toMatchObject({
      name: "OpenAI Chat 备用",
      protocol: "openai_responses",
      syncedModels: ["gpt-5"],
      customModels: ["my-custom-o4"],
    });
  });

  it("安全策略分组支持五工具默认权限、只读高危基线、自定义规则约束与禁用路径增删重置", async () => {
    const user = userEvent.setup();
    const savedPolicies: SaveSecurityPolicyInput[] = [];
    const onSaveSecurityPolicy = vi.fn(async (input: SaveSecurityPolicyInput) => {
      savedPolicies.push(input);
    });

    renderSettings({ initialTab: "security", onSaveSecurityPolicy, aboutSlot: null });

    // 高危命令拒绝基线固定只读“强制开启”。
    expect(screen.getByText("高危命令拒绝基线")).toBeVisible();
    expect(screen.getByText("强制开启")).toBeVisible();

    // 修改内置工具默认权限。
    await pickCustomSelectOption(user, "写入文件（file_write）", "允许（工作区内）");
    await pickCustomSelectOption(user, "编辑文件（file_edit）", "一律拒绝");

    // 新增自定义规则：先测 allow 约束（无“全部工具”与“仅工作区外”），再建 terminal_exec 规则。
    await user.click(screen.getByRole("button", { name: "新增规则" }));
    await pickCustomSelectOption(user, "策略动作", "允许（allow）");

    await user.click(screen.getByRole("combobox", { name: "目标工具" }));
    expect(within(screen.getByRole("listbox")).queryByRole("option", { name: "全部工具" })).toBeNull();
    await user.click(
      within(screen.getByRole("listbox")).getByRole("option", { name: "terminal_exec（受控终端）" }),
    );

    await user.click(screen.getByRole("combobox", { name: "工作区边界" }));
    expect(
      within(screen.getByRole("listbox")).queryByRole("option", { name: "仅工作区外" }),
    ).toBeNull();
    await user.keyboard("{Escape}");

    expect(screen.getByLabelText("命令模式（可选）")).toBeVisible();
    await user.type(screen.getByLabelText("命令模式（可选）"), "cargo test*");
    // 在规则说明输入框按 Enter 应触发规则子表单“应用规则”，绝不误触外层保存安全策略并丢弃草稿。
    await user.type(screen.getByLabelText("规则说明"), "允许运行本地测试{enter}");
    expect(savedPolicies).toHaveLength(0);
    expect(screen.getByText(/允许运行本地测试/)).toBeInTheDocument();

    // 禁用路径：新增一条、移除一条、再点击“恢复默认”回到 9 条。
    const deniedInput = screen.getByLabelText("新增禁用路径");
    await user.type(deniedInput, "**/*.secret");
    await user.click(screen.getByRole("button", { name: "添加" }));
    const deniedList = screen.getByRole("list", { name: "禁用路径列表" });
    expect(within(deniedList).getByText("**/*.secret")).toBeInTheDocument();

    await user.click(screen.getByRole("button", { name: "移除禁用路径 **/*.pem" }));
    expect(within(deniedList).queryByText("**/*.pem")).toBeNull();

    await user.click(screen.getByRole("button", { name: "恢复默认" }));
    expect(within(deniedList).getAllByRole("listitem")).toHaveLength(9);

    // 提交保存安全策略，且负载绝不包含 enableHighRiskCommandBaseline。
    await user.click(screen.getByRole("button", { name: "保存安全策略" }));
    expect(savedPolicies).toHaveLength(1);
    expect(savedPolicies[0]?.builtinDefaults).toEqual({
      fileRead: "allow",
      fileList: "allow",
      fileWrite: "allow",
      fileEdit: "deny",
      terminalExec: "ask",
    });
    expect(savedPolicies[0]?.customRules).toHaveLength(2);
    expect(savedPolicies[0]?.deniedPathPatterns).toHaveLength(9);
    expect("enableHighRiskCommandBaseline" in (savedPolicies[0] ?? {})).toBe(false);
    expect(screen.getByRole("status")).toHaveTextContent("安全策略已持久化保存");
  });

  it("编辑中删除靠前的自定义规则时自动修正 editingIndex，应用后不覆写错位规则且无重复 ID", async () => {
    const user = userEvent.setup();
    const savedPolicies: SaveSecurityPolicyInput[] = [];
    const onSaveSecurityPolicy = vi.fn(async (input: SaveSecurityPolicyInput) => {
      savedPolicies.push(input);
    });
    const threeRulesPolicy: SecurityPolicyDto = {
      ...basePolicy,
      customRules: [
        {
          id: "rule-0",
          effect: "deny",
          toolName: "file_write",
          workspaceBoundary: "inside_workspace",
          pathPattern: "locked/**",
          reason: "禁止修改 locked",
        },
        {
          id: "rule-1",
          effect: "ask",
          riskLevel: "medium",
          toolName: "file_edit",
          workspaceBoundary: "inside_workspace",
          pathPattern: "docs/**",
          reason: "修改文档前确认",
        },
        {
          id: "rule-2",
          effect: "allow",
          toolName: "terminal_exec",
          workspaceBoundary: "any",
          commandPattern: "git status*",
          reason: "允许 git status",
        },
      ],
    };

    renderSettings({
      initialTab: "security",
      securityPolicy: threeRulesPolicy,
      onSaveSecurityPolicy,
      aboutSlot: null,
    });

    // 展开编辑第 2 条规则（index 1 -> rule-1），再删除第 1 条规则（index 0 -> rule-0）。
    await user.click(screen.getByRole("button", { name: "编辑规则 rule-1" }));
    await user.click(screen.getByRole("button", { name: "删除规则 rule-0" }));

    const reasonInput = screen.getByLabelText("规则说明");
    await user.clear(reasonInput);
    await user.type(reasonInput, "修改文档前必须二次确认");
    await user.click(screen.getByRole("button", { name: "应用规则" }));

    await user.click(screen.getByRole("button", { name: "保存安全策略" }));
    expect(savedPolicies).toHaveLength(1);
    expect(savedPolicies[0]?.customRules.map((r) => [r.id, r.reason])).toEqual([
      ["rule-1", "修改文档前必须二次确认"],
      ["rule-2", "允许 git status"],
    ]);
  });

  it("桌面端加载中/读取失败及浏览器预览模式均禁用写操作并准确提示", async () => {
    const user = userEvent.setup();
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

    expect(screen.getByText("正在读取连接配置与系统钥匙串状态")).toBeVisible();
    expect(screen.getByRole("button", { name: "新增配置" })).toBeDisabled();

    await user.click(screen.getByRole("tab", { name: "安全与权限" }));
    expect(screen.getByText("正在读取持久化安全策略")).toBeVisible();
    expect(screen.getByRole("button", { name: "保存安全策略" })).toBeDisabled();

    rerender(
      <SettingsView
        theme="system"
        onThemeChange={vi.fn()}
        isDesktop
        runtimeStatus={null}
        runtimeLoading={false}
        runtimeError={{
          code: "STORAGE_ERROR",
          message: "connection.json 权限不足",
          retryable: false,
        }}
        securityPolicy={null}
        securityPolicyLoading={false}
        securityPolicyError={{
          code: "STORAGE_ERROR",
          message: "policy.json 权限不足",
          retryable: false,
        }}
        onSaveProfile={vi.fn().mockResolvedValue(undefined)}
        onDeleteProfile={vi.fn().mockResolvedValue(undefined)}
        onSyncModels={vi.fn().mockResolvedValue({ models: [] })}
        onSelectActiveModel={vi.fn().mockResolvedValue(undefined)}
        onSaveSecurityPolicy={vi.fn().mockResolvedValue(undefined)}
        aboutSlot={null}
      />,
    );

    expect(screen.getByRole("alert")).toHaveTextContent("无法读取安全策略：policy.json 权限不足");
    expect(screen.getByRole("button", { name: "保存安全策略" })).toBeDisabled();

    await user.click(screen.getByRole("tab", { name: "模型与连接" }));
    expect(screen.getByRole("alert")).toHaveTextContent(
      "无法读取运行时配置：connection.json 权限不足",
    );
    expect(screen.getByRole("button", { name: "新增配置" })).toBeDisabled();

    // 浏览器预览态不报红框 alert，仅展示平静状态提示并禁用持久化按钮。
    rerender(
      <SettingsView
        theme="system"
        onThemeChange={vi.fn()}
        isDesktop={false}
        runtimeStatus={null}
        runtimeLoading={false}
        runtimeError={null}
        securityPolicy={null}
        securityPolicyLoading={false}
        securityPolicyError={null}
        onSaveProfile={vi.fn().mockResolvedValue(undefined)}
        onDeleteProfile={vi.fn().mockResolvedValue(undefined)}
        onSyncModels={vi.fn().mockResolvedValue({ models: [] })}
        onSelectActiveModel={vi.fn().mockResolvedValue(undefined)}
        onSaveSecurityPolicy={vi.fn().mockResolvedValue(undefined)}
        aboutSlot={null}
      />,
    );

    expect(screen.queryByRole("alert")).toBeNull();
    expect(screen.getByText(/浏览器预览模式未连接系统钥匙串/)).toBeVisible();
    expect(screen.getByRole("button", { name: "新增配置" })).toBeDisabled();

    await user.click(screen.getByRole("tab", { name: "安全与权限" }));
    expect(screen.queryByRole("alert")).toBeNull();
    expect(screen.getByText(/浏览器预览模式下不可读取或保存本地安全策略/)).toBeVisible();
    expect(screen.getByRole("button", { name: "保存安全策略" })).toBeDisabled();
  });

  it("macOS 平台为设置导航顶部拖拽区预留 72px 交通灯安全距，Windows 保持紧凑内边距", () => {
    const { rerender } = renderSettings({ platform: "macos" });
    const macNav = screen.getByRole("navigation", { name: "设置导航" });
    const macDragBar = macNav.querySelector("[data-tauri-drag-region]");
    expect(macDragBar).not.toBeNull();
    expect(macDragBar).toHaveClass("pl-[72px]");
    expect(macDragBar).not.toHaveClass("pl-2.5");

    rerender(
      <SettingsView
        theme="system"
        onThemeChange={vi.fn()}
        isDesktop
        platform="windows"
        runtimeStatus={baseStatus}
        securityPolicy={basePolicy}
        onSaveProfile={vi.fn().mockResolvedValue(undefined)}
        onDeleteProfile={vi.fn().mockResolvedValue(undefined)}
        onSyncModels={vi.fn().mockResolvedValue({ models: [] })}
        onSelectActiveModel={vi.fn().mockResolvedValue(undefined)}
        onSaveSecurityPolicy={vi.fn().mockResolvedValue(undefined)}
        aboutSlot={null}
      />,
    );
    const winDragBar = screen
      .getByRole("navigation", { name: "设置导航" })
      .querySelector("[data-tauri-drag-region]");
    expect(winDragBar).toHaveClass("pl-2.5");
    expect(winDragBar).not.toHaveClass("pl-[72px]");
  });
});
