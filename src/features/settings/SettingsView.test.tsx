import { render, screen, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { describe, expect, it, vi } from "vitest";

import type { SaveSecurityPolicyInput, SecurityPolicyDto } from "@/types/ipc-policy";
import type {
  ProviderPresetDto,
  ProviderProfileDto,
  ReasoningEffort,
  RuntimeStatusDto,
  SaveProviderProfileInput,
  SyncProviderModelsInput,
} from "@/types/ipc-provider";

import type { RefreshProviderModelsOutcome } from "./provider-profile-draft";
import { SettingsView } from "./SettingsView";

const ANTHROPIC_EFFORTS: ReasoningEffort[] = ["low", "medium", "high", "xhigh", "max"];
const OPENAI_EFFORTS: ReasoningEffort[] = [
  "none",
  "minimal",
  "low",
  "medium",
  "high",
  "xhigh",
  "max",
];

const TEST_PROVIDER_PRESETS: ProviderPresetDto[] = [
  { id: "anthropic", name: "Anthropic", protocol: "anthropic_messages", baseUrl: "https://api.anthropic.com", supportsModelListing: true, defaultModels: [] },
  { id: "openai", name: "OpenAI", protocol: "openai_responses", baseUrl: "https://api.openai.com", supportsModelListing: true, defaultModels: [] },
  { id: "deepseek", name: "DeepSeek", protocol: "openai_chat_completions", baseUrl: "https://api.deepseek.com", supportsModelListing: true, defaultModels: [] },
  { id: "openrouter", name: "OpenRouter", protocol: "openai_chat_completions", baseUrl: "https://openrouter.ai/api", supportsModelListing: true, defaultModels: [] },
  { id: "moonshot", name: "Moonshot（Kimi）", protocol: "openai_chat_completions", baseUrl: "https://api.moonshot.cn", supportsModelListing: true, defaultModels: [] },
  { id: "zhipu", name: "智谱", protocol: "openai_chat_completions", baseUrl: "https://open.bigmodel.cn/api/paas", supportsModelListing: false, defaultModels: ["glm-5.4"] },
  { id: "dashscope", name: "通义（DashScope）", protocol: "openai_chat_completions", baseUrl: "https://dashscope.aliyuncs.com/compatible-mode", supportsModelListing: false, defaultModels: ["qwen4-max", "qwen3.7-plus", "qwen3.8-flash"] },
];

const baseStatus: RuntimeStatusDto = {
  platform: "windows",
  activeProfileId: "ant-main",
  activeModel: "claude-sonnet-4-5",
  maxSteps: null,
  providerPresets: TEST_PROVIDER_PRESETS,
  profiles: [
    {
      id: "ant-main",
      name: "Anthropic 官方",
      preset: "anthropic",
      protocol: "anthropic_messages",
      baseUrl: "https://api.anthropic.com",
      maxOutputTokens: null,
      syncedModels: ["claude-sonnet-4-5", "claude-3-7-sonnet"],
      customModels: ["claude-custom-preview"],
      reasoningEfforts: {},
      supportedReasoningEfforts: ANTHROPIC_EFFORTS,
      supportsModelListing: true,
      apiKeyConfigured: true,
    },
    {
      id: "ant-relay",
      name: "Anthropic 公司中转",
      preset: "custom",
      protocol: "anthropic_messages",
      baseUrl: "https://relay.example.com",
      custom: {
        protocol: "anthropic_messages",
        baseUrl: "https://relay.example.com",
        authMode: "bearer",
      },
      maxOutputTokens: 8192,
      syncedModels: ["claude-sonnet-4-5"],
      customModels: [],
      reasoningEfforts: {},
      supportedReasoningEfforts: ANTHROPIC_EFFORTS,
      supportsModelListing: true,
      apiKeyConfigured: false,
    },
    {
      id: "chat-gateway",
      name: "OpenAI Chat 网关",
      preset: "custom",
      protocol: "openai_chat_completions",
      baseUrl: "https://chat-gw.example.com",
      custom: {
        protocol: "openai_chat_completions",
        baseUrl: "https://chat-gw.example.com",
        includeUsage: true,
      },
      maxOutputTokens: null,
      syncedModels: ["deepseek-chat"],
      customModels: [],
      reasoningEfforts: {},
      supportedReasoningEfforts: OPENAI_EFFORTS,
      supportsModelListing: true,
      apiKeyConfigured: true,
    },
  ],
};

const basePolicy: SecurityPolicyDto = {
  builtinDefaults: {
    fileRead: "allow",
    fileList: "allow",
    fileWrite: "allow",
    fileEdit: "allow",
    terminalExec: "allow",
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

function buildSavedStatus(
  status: RuntimeStatusDto,
  input: SaveProviderProfileInput,
): RuntimeStatusDto {
  const existing = status.profiles.find((p) => p.id === input.id);
  const presetMeta =
    input.preset === "custom"
      ? undefined
      : status.providerPresets.find((p) => p.id === input.preset);
  const protocol =
    input.preset === "custom"
      ? (input.custom?.protocol ?? "anthropic_messages")
      : (presetMeta?.protocol ?? "anthropic_messages");
  const baseUrl =
    input.preset === "custom" ? (input.custom?.baseUrl ?? "") : (presetMeta?.baseUrl ?? "");
  const supportsModelListing =
    input.preset === "custom" ? true : (presetMeta?.supportsModelListing ?? true);
  const apiKeyConfigured = input.clearApiKey
    ? false
    : typeof input.apiKey === "string" && input.apiKey.trim() !== ""
      ? true
      : (existing?.apiKeyConfigured ?? false);
  const nextProfile: ProviderProfileDto = {
    id: input.id,
    name: input.name,
    preset: input.preset,
    protocol,
    baseUrl,
    ...(input.preset === "custom" && input.custom ? { custom: { ...input.custom } } : {}),
    maxOutputTokens: protocol === "anthropic_messages" ? (input.maxOutputTokens ?? null) : null,
    syncedModels: [...input.syncedModels],
    customModels: [...input.customModels],
    reasoningEfforts: existing?.reasoningEfforts ?? {},
    supportedReasoningEfforts: protocol === "anthropic_messages" ? ANTHROPIC_EFFORTS : OPENAI_EFFORTS,
    supportsModelListing,
    apiKeyConfigured,
  };
  const nextProfiles = existing
    ? status.profiles.map((p) => (p.id === input.id ? nextProfile : p))
    : [...status.profiles, nextProfile];
  return {
    ...status,
    profiles: nextProfiles,
  };
}

function renderSettings(overrides?: Partial<React.ComponentProps<typeof SettingsView>>) {
  const initialStatus =
    overrides && "runtimeStatus" in overrides ? (overrides.runtimeStatus ?? null) : baseStatus;
  const onThemeChange = overrides?.onThemeChange ?? vi.fn();
  const onSaveProfile =
    overrides?.onSaveProfile ??
    vi.fn(async (input: SaveProviderProfileInput) =>
      buildSavedStatus(initialStatus ?? baseStatus, input),
    );
  const onDeleteProfile = overrides?.onDeleteProfile ?? vi.fn().mockResolvedValue(undefined);
  const onSyncModels =
    overrides?.onSyncModels ??
    vi.fn().mockResolvedValue({ models: ["claude-sonnet-4-5", "claude-opus-4-1"] });
  const onRefreshModels =
    overrides?.onRefreshModels ??
    vi.fn(
      async (profileId: string): Promise<RefreshProviderModelsOutcome> => ({
        status: "updated",
        runtimeStatus: {
          ...(initialStatus ?? baseStatus),
          profiles: (initialStatus ?? baseStatus).profiles.map((p) =>
            p.id === profileId
              ? { ...p, syncedModels: ["claude-sonnet-4-5", "claude-opus-4-1"] }
              : p,
          ),
        },
      }),
    );
  const onSelectActiveModel =
    overrides?.onSelectActiveModel ?? vi.fn().mockResolvedValue(undefined);
  const onSetMaxSteps = overrides?.onSetMaxSteps ?? vi.fn().mockResolvedValue(undefined);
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
      runtimeStatus={initialStatus}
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
      onRefreshModels={onRefreshModels}
      onSelectActiveModel={onSelectActiveModel}
      onSetMaxSteps={onSetMaxSteps}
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
    onRefreshModels,
    onSelectActiveModel,
    onSetMaxSteps,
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

  it("编辑配置弹窗：预设服务商只读且不显协议与 URL、留空不传 apiKey、新密钥触发自动同步、行内清除刷新占位、非法 URL 报错留窗、删除经二次确认", async () => {
    const user = userEvent.setup();
    const submitted: SaveProviderProfileInput[] = [];
    const onSaveProfile = vi.fn(async (input: SaveProviderProfileInput) => {
      submitted.push(input);
      return buildSavedStatus(baseStatus, input);
    });
    const onRefreshModels = vi.fn(
      async (profileId: string): Promise<RefreshProviderModelsOutcome> => ({
        status: "updated",
        runtimeStatus: {
          ...baseStatus,
          profiles: baseStatus.profiles.map((p) =>
            p.id === profileId
              ? { ...p, syncedModels: ["claude-sonnet-4-5", "claude-opus-4-1"] }
              : p,
          ),
        },
      }),
    );
    const onDeleteProfile = vi.fn().mockResolvedValue(undefined);

    renderSettings({
      initialTab: "providers",
      onSaveProfile,
      onRefreshModels,
      onDeleteProfile,
      aboutSlot: null,
    });

    // 打开首个配置（Anthropic 官方预设）的编辑对话框：服务商显示只读文字，不渲染接口类型、Base URL、独立钥匙串状态与会话状态模式行。
    await user.click(screen.getByRole("button", { name: "编辑 Anthropic 官方" }));
    let editorDialog = screen.getByRole("dialog", { name: "编辑连接配置：Anthropic 官方" });
    expect(editorDialog).toHaveAttribute("aria-modal", "true");
    expect(within(editorDialog).getByText("Anthropic")).toBeVisible();
    expect(within(editorDialog).queryByRole("combobox", { name: "服务商" })).toBeNull();
    expect(within(editorDialog).queryByRole("combobox", { name: "接口类型" })).toBeNull();
    expect(within(editorDialog).queryByLabelText("Base URL")).toBeNull();
    expect(within(editorDialog).queryByText("钥匙串状态")).toBeNull();
    expect(within(editorDialog).queryByText("会话状态模式")).toBeNull();
    expect(within(editorDialog).getByLabelText("API 密钥")).toHaveAttribute(
      "placeholder",
      "已配置，留空保持不变",
    );
    expect(within(editorDialog).getByRole("button", { name: "清除" })).toBeVisible();

    await user.click(within(editorDialog).getByRole("button", { name: "保存配置" }));
    expect(submitted).toHaveLength(1);
    expect("apiKey" in (submitted[0] ?? {})).toBe(false);
    expect(submitted[0]?.id).toBe("ant-main");
    expect(submitted[0]?.preset).toBe("anthropic");
    expect(submitted[0]?.custom).toBeUndefined();
    expect(onRefreshModels).not.toHaveBeenCalled();
    expect(screen.queryByRole("dialog")).toBeNull();
    expect(screen.getByRole("status")).toHaveTextContent("连接配置已保存");

    // 重新打开编辑弹窗，传入新密钥保存后弹窗自动关闭并按需调用一次 refresh_provider_models。
    await user.click(screen.getByRole("button", { name: "编辑 Anthropic 官方" }));
    editorDialog = screen.getByRole("dialog", { name: "编辑连接配置：Anthropic 官方" });
    await user.type(within(editorDialog).getByLabelText("API 密钥"), "sk-ant-new-secret-999");
    await user.click(within(editorDialog).getByRole("button", { name: "保存配置" }));

    expect(submitted[1]?.apiKey).toBe("sk-ant-new-secret-999");
    expect(onRefreshModels).toHaveBeenCalledTimes(1);
    expect(onRefreshModels).toHaveBeenCalledWith("ant-main");
    expect(screen.queryByRole("dialog")).toBeNull();
    expect(await screen.findByRole("status")).toHaveTextContent("连接配置已保存，已同步 2 个模型");

    await user.click(screen.getByRole("button", { name: "编辑 Anthropic 官方" }));
    editorDialog = screen.getByRole("dialog", { name: "编辑连接配置：Anthropic 官方" });
    expect((within(editorDialog).getByLabelText("API 密钥") as HTMLInputElement).value).toBe("");

    // 点击行内“清除”按钮仅传 clearApiKey 而不传 apiKey，弹窗保持打开，占位切为“输入 API 密钥”且“清除”按钮消失。
    await user.click(within(editorDialog).getByRole("button", { name: "清除" }));
    expect(submitted[2]).toMatchObject({
      id: "ant-main",
      preset: "anthropic",
      clearApiKey: true,
    });
    expect("apiKey" in (submitted[2] ?? {})).toBe(false);
    expect(within(editorDialog).getByRole("status")).toHaveTextContent(
      "已清除该配置在系统钥匙串中的密钥",
    );
    expect(within(editorDialog).getByLabelText("API 密钥")).toHaveAttribute(
      "placeholder",
      "输入 API 密钥",
    );
    expect(within(editorDialog).queryByRole("button", { name: "清除" })).toBeNull();
    await user.click(within(editorDialog).getByRole("button", { name: "取消" }));
    expect(screen.queryByRole("dialog")).toBeNull();

    // 在已配密钥的自定义配置上提交非法 Base URL：报错时弹窗保持打开、展示 role=alert 且保留既有占位与清除按钮。
    await user.click(screen.getByRole("button", { name: "编辑 OpenAI Chat 网关" }));
    editorDialog = screen.getByRole("dialog", { name: "编辑连接配置：OpenAI Chat 网关" });
    expect(within(editorDialog).getByText("自定义")).toBeVisible();
    onSaveProfile.mockRejectedValueOnce({
      code: "INVALID_INPUT",
      message: "baseUrl 仅允许 http:// 或 https:// 协议",
      retryable: false,
    });
    const urlInput = within(editorDialog).getByLabelText("Base URL");
    await user.clear(urlInput);
    await user.type(urlInput, "file:///etc/passwd");
    await user.click(within(editorDialog).getByRole("button", { name: "保存配置" }));

    const alert = await within(editorDialog).findByRole("alert");
    expect(alert).toHaveTextContent("baseUrl 仅允许 http:// 或 https:// 协议");
    expect(alert).toHaveClass("bg-danger-soft", "text-danger", "text-ui", "rounded-sm");
    expect(within(editorDialog).getByLabelText("API 密钥")).toHaveAttribute(
      "placeholder",
      "已配置，留空保持不变",
    );
    expect(within(editorDialog).getByRole("button", { name: "清除" })).toBeVisible();

    await user.click(within(editorDialog).getByRole("button", { name: "取消" }));
    expect(screen.queryByRole("dialog")).toBeNull();

    // 删除第二个配置先弹二次确认对话框，默认焦点落在“取消”，取消不调用 onDeleteProfile。
    await user.click(screen.getByRole("button", { name: "删除连接配置 Anthropic 公司中转" }));
    expect(onDeleteProfile).not.toHaveBeenCalled();
    let confirmDialog = screen.getByRole("dialog", { name: "删除连接配置" });
    expect(confirmDialog).toHaveTextContent("Anthropic 公司中转");
    expect(within(confirmDialog).getByRole("button", { name: "取消" })).toHaveFocus();
    await user.click(within(confirmDialog).getByRole("button", { name: "取消" }));
    expect(screen.queryByRole("dialog")).toBeNull();
    expect(onDeleteProfile).not.toHaveBeenCalled();

    // 再次点击删除并在失败时保留确认弹窗展示 role=alert，随后重试确认成功删除。
    onDeleteProfile.mockRejectedValueOnce({
      code: "CREDENTIAL_ERROR",
      message: "钥匙串清理失败",
      retryable: true,
    });
    await user.click(screen.getByRole("button", { name: "删除连接配置 Anthropic 公司中转" }));
    confirmDialog = screen.getByRole("dialog", { name: "删除连接配置" });
    await user.click(within(confirmDialog).getByRole("button", { name: "确认删除" }));
    expect(await within(confirmDialog).findByRole("alert")).toHaveTextContent("钥匙串清理失败");

    await user.click(within(confirmDialog).getByRole("button", { name: "确认删除" }));
    expect(onDeleteProfile).toHaveBeenCalledWith("ant-relay");
    expect(screen.queryByRole("dialog")).toBeNull();
    expect(screen.getByRole("status")).toHaveTextContent("已删除连接配置并清理系统钥匙串密钥");
  });

  it("支持在弹窗内新建自定义三协议配置、按类型显隐高级区、同步模型保留自定义模型、手动增删与关键字筛选", async () => {
    const user = userEvent.setup();
    const syncedInputs: SyncProviderModelsInput[] = [];
    const savedInputs: SaveProviderProfileInput[] = [];
    const onSyncModels = vi.fn(async (input: SyncProviderModelsInput) => {
      syncedInputs.push(input);
      return { models: ["gpt-5", "gpt-5-mini"] };
    });
    const onSaveProfile = vi.fn(async (input: SaveProviderProfileInput) => {
      savedInputs.push(input);
      return buildSavedStatus(baseStatus, input);
    });

    renderSettings({ initialTab: "providers", onSyncModels, onSaveProfile, aboutSlot: null });

    await user.click(screen.getByRole("button", { name: "新增配置" }));
    const dialog = screen.getByRole("dialog", { name: "新增连接配置" });
    await pickCustomSelectOption(user, "服务商", "自定义");
    expect(within(dialog).getByLabelText("配置名称")).toHaveValue("");
    expect(within(dialog).getByLabelText("Base URL")).toHaveAttribute(
      "placeholder",
      "https://api.example.com",
    );
    await user.type(within(dialog).getByLabelText("配置名称"), "OpenAI Chat 备用");
    await pickCustomSelectOption(user, "接口类型", "OpenAI Chat Completions");

    // 自定义 OpenAI Chat 的高级区默认折叠，展开后仅含“流式用量统计”，无“系统提示词角色”与“输出上限字段”。
    const advancedToggle = within(dialog).getByRole("button", { name: /高级选项/ });
    expect(advancedToggle).toHaveAttribute("aria-expanded", "false");
    expect(within(dialog).queryByRole("combobox", { name: "流式用量统计" })).toBeNull();
    await user.click(advancedToggle);
    expect(advancedToggle).toHaveAttribute("aria-expanded", "true");
    expect(within(dialog).queryByRole("combobox", { name: "系统提示词角色" })).toBeNull();
    expect(within(dialog).queryByRole("combobox", { name: "输出上限字段" })).toBeNull();
    expect(within(dialog).getByRole("combobox", { name: "流式用量统计" })).toBeVisible();

    // 切到 OpenAI Responses 后不渲染高级区且不出现已删“会话状态模式 / 无状态”，先填入 Base URL 再同步模型。
    await pickCustomSelectOption(user, "接口类型", "OpenAI Responses");
    expect(within(dialog).queryByRole("button", { name: /高级选项/ })).toBeNull();
    expect(within(dialog).queryByText("会话状态模式")).toBeNull();
    expect(within(dialog).queryByText("无状态")).toBeNull();
    await user.type(within(dialog).getByLabelText("Base URL"), "https://gateway.example.com");

    // 先手动添加一个自定义模型，再执行同步，确认自定义模型不被覆盖。
    await user.type(within(dialog).getByLabelText("手动添加模型"), "my-custom-o4");
    await user.click(within(dialog).getByRole("button", { name: "添加" }));
    await user.type(within(dialog).getByLabelText("API 密钥"), "sk-openai-temp-key");
    await user.click(within(dialog).getByRole("button", { name: "同步模型" }));

    expect(syncedInputs).toHaveLength(1);
    expect(syncedInputs[0]).toEqual({
      preset: "custom",
      custom: {
        protocol: "openai_responses",
        baseUrl: "https://gateway.example.com",
      },
      apiKey: "sk-openai-temp-key",
    });

    const modelList = within(dialog).getByRole("list", { name: "模型列表" });
    expect(within(modelList).getByText("gpt-5")).toBeInTheDocument();
    expect(within(modelList).getByText("gpt-5-mini")).toBeInTheDocument();
    expect(within(modelList).getByText("my-custom-o4")).toBeInTheDocument();

    // 关键字筛选仅展示匹配项，在筛选框按 Enter 不得意外提交外层配置表单，清空后恢复。
    const filterInput = within(dialog).getByLabelText("筛选可用模型");
    await user.type(filterInput, "custom{enter}");
    expect(savedInputs).toHaveLength(0);
    expect(within(modelList).queryByText("gpt-5")).toBeNull();
    expect(within(modelList).getByText("my-custom-o4")).toBeInTheDocument();
    await user.clear(filterInput);

    // 移除一个同步模型后保存，校验弹窗自动关闭且 syncedModels 与 customModels 分离提交。
    await user.click(within(dialog).getByRole("button", { name: "移除模型 gpt-5-mini" }));
    await user.click(within(dialog).getByRole("button", { name: "保存配置" }));
    expect(savedInputs).toHaveLength(1);
    expect(savedInputs[0]).toMatchObject({
      name: "OpenAI Chat 备用",
      preset: "custom",
      custom: {
        protocol: "openai_responses",
        baseUrl: "https://gateway.example.com",
      },
      syncedModels: ["gpt-5"],
      customModels: ["my-custom-o4"],
    });
    expect(screen.queryByRole("dialog")).toBeNull();
  });

  it("安全策略分组支持五工具默认权限、只读高危基线、弹窗内自定义规则约束（含 Esc 优先关 Select）与原位禁用路径增删重置", async () => {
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
    await pickCustomSelectOption(user, "写入文件（file_write）", "每次询问");
    await pickCustomSelectOption(user, "编辑文件（file_edit）", "一律拒绝");

    // 新增自定义规则：打开模态对话框，测 allow 约束与 Esc 优先关闭 Select 不关对话框。
    await user.click(screen.getByRole("button", { name: "新增规则" }));
    const ruleDialog = screen.getByRole("dialog", { name: "新增自定义规则" });

    // 留空“规则说明”直接提交应在弹窗底栏展示 role=alert 校验报错且不关闭弹窗。
    await user.click(within(ruleDialog).getByRole("button", { name: "应用规则" }));
    const ruleValidationAlert = within(ruleDialog).getByRole("alert");
    expect(ruleValidationAlert).toHaveTextContent("规则说明不能为空");
    expect(screen.getByRole("dialog", { name: "新增自定义规则" })).toBeInTheDocument();

    await pickCustomSelectOption(user, "策略动作", "允许（allow）");

    await user.click(within(ruleDialog).getByRole("combobox", { name: "目标工具" }));
    expect(within(screen.getByRole("listbox")).queryByRole("option", { name: "全部工具" })).toBeNull();
    await user.click(
      within(screen.getByRole("listbox")).getByRole("option", { name: "terminal_exec（受控终端）" }),
    );

    await user.click(within(ruleDialog).getByRole("combobox", { name: "工作区边界" }));
    expect(
      within(screen.getByRole("listbox")).queryByRole("option", { name: "仅工作区外" }),
    ).toBeNull();
    await user.keyboard("{Escape}");
    expect(screen.queryByRole("listbox")).toBeNull();
    expect(screen.getByRole("dialog", { name: "新增自定义规则" })).toBeInTheDocument();

    expect(within(ruleDialog).getByLabelText("命令模式（可选）")).toBeVisible();
    await user.type(within(ruleDialog).getByLabelText("命令模式（可选）"), "cargo test*");
    // 在规则说明输入框按 Enter 应触发规则对话框“应用规则”并关闭弹窗，绝不误触主页面保存安全策略。
    await user.type(within(ruleDialog).getByLabelText("规则说明"), "允许运行本地测试{enter}");
    expect(screen.queryByRole("dialog")).toBeNull();
    expect(savedPolicies).toHaveLength(0);
    expect(screen.getByText(/允许运行本地测试/)).toBeInTheDocument();

    // 禁用路径保持原位行内输入：新增一条、移除一条、再点击“恢复默认”回到 9 条。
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
      fileWrite: "ask",
      fileEdit: "deny",
      terminalExec: "allow",
    });
    expect(savedPolicies[0]?.customRules).toHaveLength(2);
    expect(savedPolicies[0]?.deniedPathPatterns).toHaveLength(9);
    expect("enableHighRiskCommandBaseline" in (savedPolicies[0] ?? {})).toBe(false);
    expect(screen.getByRole("status")).toHaveTextContent("安全策略已持久化保存");
  });

  it("自定义规则弹窗支持取消丢弃草稿、删除靠前规则后编辑后续规则且不覆写错位", async () => {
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

    // 先打开编辑 rule-1 修改说明后取消，原规则说明保持不变。
    await user.click(screen.getByRole("button", { name: "编辑规则 rule-1" }));
    const canceledDialog = screen.getByRole("dialog", { name: "编辑规则：rule-1" });
    await user.clear(within(canceledDialog).getByLabelText("规则说明"));
    await user.type(within(canceledDialog).getByLabelText("规则说明"), "未保存的草稿");
    await user.click(within(canceledDialog).getByRole("button", { name: "取消" }));
    expect(screen.queryByRole("dialog")).toBeNull();
    expect(screen.getByText(/修改文档前确认/)).toBeInTheDocument();

    // 删除第 1 条规则（rule-0）后再编辑 rule-1 并应用保存，顺序与内容无错位。
    await user.click(screen.getByRole("button", { name: "删除规则 rule-0" }));
    await user.click(screen.getByRole("button", { name: "编辑规则 rule-1" }));
    const editDialog = screen.getByRole("dialog", { name: "编辑规则：rule-1" });
    const reasonInput = within(editDialog).getByLabelText("规则说明");
    await user.clear(reasonInput);
    await user.type(reasonInput, "修改文档前必须二次确认");
    await user.click(within(editDialog).getByRole("button", { name: "应用规则" }));
    expect(screen.queryByRole("dialog")).toBeNull();

    await user.click(screen.getByRole("button", { name: "保存安全策略" }));
    expect(savedPolicies).toHaveLength(1);
    expect(savedPolicies[0]?.customRules.map((r) => [r.id, r.reason])).toEqual([
      ["rule-1", "修改文档前必须二次确认"],
      ["rule-2", "允许 git status"],
    ]);
  });

  it("保存配置与删除配置异步进行中禁用弹窗关闭按钮、屏蔽 Escape 与遮罩点击，完成后关闭", async () => {
    const user = userEvent.setup();
    let resolveSave!: (status: RuntimeStatusDto) => void;
    let resolveDelete!: () => void;
    const onSaveProfile = vi.fn(
      () =>
        new Promise<RuntimeStatusDto>((resolve) => {
          resolveSave = resolve;
        }),
    );
    const onDeleteProfile = vi.fn(
      () =>
        new Promise<void>((resolve) => {
          resolveDelete = resolve;
        }),
    );

    renderSettings({ initialTab: "providers", onSaveProfile, onDeleteProfile, aboutSlot: null });

    // 1. 保存连接配置进行中：按钮切为“保存中...”，关闭按钮禁用，Escape 与点击遮罩均不关闭。
    await user.click(screen.getByRole("button", { name: "编辑 Anthropic 官方" }));
    const editDialog = screen.getByRole("dialog", { name: "编辑连接配置：Anthropic 官方" });
    await user.click(within(editDialog).getByRole("button", { name: "保存配置" }));

    expect(within(editDialog).getByRole("button", { name: "保存中..." })).toBeDisabled();
    expect(within(editDialog).getByRole("button", { name: "关闭对话框" })).toBeDisabled();
    await user.keyboard("{Escape}");
    await user.click(editDialog.parentElement as HTMLElement);
    expect(screen.getByRole("dialog", { name: "编辑连接配置：Anthropic 官方" })).toBeInTheDocument();

    resolveSave(baseStatus);
    await vi.waitFor(() => {
      expect(screen.queryByRole("dialog")).toBeNull();
    });

    // 2. 删除连接配置进行中：按钮切为“删除中...”，关闭按钮禁用，Escape 与点击遮罩均不关闭。
    await user.click(screen.getByRole("button", { name: "删除连接配置 Anthropic 公司中转" }));
    const deleteDialog = screen.getByRole("dialog", { name: "删除连接配置" });
    await user.click(within(deleteDialog).getByRole("button", { name: "确认删除" }));

    expect(within(deleteDialog).getByRole("button", { name: "删除中..." })).toBeDisabled();
    expect(within(deleteDialog).getByRole("button", { name: "关闭对话框" })).toBeDisabled();
    await user.keyboard("{Escape}");
    await user.click(deleteDialog.parentElement as HTMLElement);
    expect(screen.getByRole("dialog", { name: "删除连接配置" })).toBeInTheDocument();

    resolveDelete();
    await vi.waitFor(() => {
      expect(screen.queryByRole("dialog")).toBeNull();
    });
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
        onSaveProfile={vi.fn().mockResolvedValue(baseStatus)}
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
        onSaveProfile={vi.fn().mockResolvedValue(baseStatus)}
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
        onSaveProfile={vi.fn().mockResolvedValue(baseStatus)}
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

  it("通用 Tab 单轮最大步数支持不限开关、整数校验、持久化保存与搜索命中", async () => {
    const user = userEvent.setup();
    const onSetMaxSteps = vi.fn().mockResolvedValue(undefined);
    renderSettings({
      initialTab: "general",
      onSetMaxSteps,
      aboutSlot: null,
    });

    // 默认 maxSteps === null：开关开启且数值输入与保存按钮禁用。
    const unlimitedSwitch = screen.getByRole("switch", { name: "不限" });
    const stepsInput = screen.getByLabelText("单轮最大步数");
    const saveButton = screen.getByRole("button", { name: "保存" });
    expect(unlimitedSwitch).toHaveAttribute("aria-checked", "true");
    expect(stepsInput).toBeDisabled();
    expect(saveButton).toBeDisabled();

    // 关闭“不限”开关后启用输入，但尚未提交不触发命令。
    await user.click(unlimitedSwitch);
    expect(unlimitedSwitch).toHaveAttribute("aria-checked", "false");
    expect(stepsInput).toBeEnabled();
    expect(onSetMaxSteps).not.toHaveBeenCalled();

    // 越界与非整数输入均就地报错且不调用命令。
    for (const invalid of ["0", "1001", "12.5", "abc"]) {
      await user.clear(stepsInput);
      await user.type(stepsInput, invalid);
      await user.click(saveButton);
      expect(screen.getByRole("alert")).toHaveTextContent("单轮最大步数须为 1 到 1000 之间的整数");
      expect(onSetMaxSteps).not.toHaveBeenCalled();
    }

    // 合法整数保存调用 set_max_steps(25)。
    await user.clear(stepsInput);
    await user.type(stepsInput, "25");
    await user.click(saveButton);
    expect(onSetMaxSteps).toHaveBeenCalledWith(25);
    expect(screen.getByRole("status")).toHaveTextContent("单轮最大步数已保存为 25 步");

    // 重新打开“不限”开关立即调用 set_max_steps(null) 并禁用数值输入。
    await user.click(unlimitedSwitch);
    expect(onSetMaxSteps).toHaveBeenLastCalledWith(null);
    expect(unlimitedSwitch).toHaveAttribute("aria-checked", "true");
    expect(stepsInput).toBeDisabled();

    // 搜索“步数”精准命中“单轮最大步数”行并隐藏无关外观组。
    const searchInput = screen.getByRole("searchbox", { name: "搜索设置" });
    await user.type(searchInput, "步数");
    expect(screen.getByLabelText("单轮最大步数")).toBeVisible();
    expect(screen.queryByRole("combobox", { name: "主题外观" })).not.toBeInTheDocument();

    // 在搜索“外观”隐藏执行分组再清空搜索后，未保存的开关与输入草稿须完整保留。
    await user.clear(searchInput);
    await user.click(unlimitedSwitch);
    await user.clear(stepsInput);
    await user.type(stepsInput, "45");
    await user.type(searchInput, "外观");
    expect(screen.getByRole("combobox", { name: "主题外观" })).toBeVisible();
    expect(screen.queryByRole("switch", { name: "不限" })).not.toBeInTheDocument();
    await user.clear(searchInput);
    expect(screen.getByRole("switch", { name: "不限" })).toHaveAttribute("aria-checked", "false");
    expect(screen.getByLabelText("单轮最大步数")).toHaveValue("45");
  });

  it("通用 Tab 单轮最大步数支持非空初值回显、外部状态刷新同步与 onSetMaxSteps 失败回滚", async () => {
    const user = userEvent.setup();
    const onSetMaxSteps = vi.fn().mockResolvedValue(undefined);
    const initialStatus: RuntimeStatusDto = { ...baseStatus, maxSteps: 40 };

    const { rerender } = renderSettings({
      initialTab: "general",
      runtimeStatus: initialStatus,
      onSetMaxSteps,
      aboutSlot: null,
    });

    const unlimitedSwitch = screen.getByRole("switch", { name: "不限" });
    const stepsInput = screen.getByLabelText("单轮最大步数");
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
    expect(stepsInput).toBeEnabled();
    expect(screen.queryByText(/已设为不限/)).toBeNull();

    // 2. 保存新数值但后端拒绝时，展示 role=alert 且不显示已保存 status。
    onSetMaxSteps.mockRejectedValueOnce({
      code: "STORAGE_ERROR",
      message: "步数保存失败",
      retryable: false,
    });
    await user.clear(stepsInput);
    await user.type(stepsInput, "60");
    await user.click(saveButton);
    expect(onSetMaxSteps).toHaveBeenLastCalledWith(60);
    expect(await screen.findByRole("alert")).toHaveTextContent("步数保存失败");
    expect(screen.queryByText(/单轮最大步数已保存/)).toBeNull();

    // 3. 外部 runtimeStatus.maxSteps 变更时，输入框与不限开关同步刷新。
    const updatedStatus: RuntimeStatusDto = { ...baseStatus, maxSteps: 120 };
    rerender(
      <SettingsView
        theme="system"
        onThemeChange={vi.fn()}
        isDesktop
        platform="windows"
        initialTab="general"
        runtimeStatus={updatedStatus}
        securityPolicy={basePolicy}
        onSaveProfile={vi.fn().mockResolvedValue(updatedStatus)}
        onDeleteProfile={vi.fn().mockResolvedValue(undefined)}
        onSyncModels={vi.fn().mockResolvedValue({ models: [] })}
        onSelectActiveModel={vi.fn().mockResolvedValue(undefined)}
        onSetMaxSteps={onSetMaxSteps}
        onSaveSecurityPolicy={vi.fn().mockResolvedValue(undefined)}
        aboutSlot={null}
      />,
    );
    expect(screen.getByRole("switch", { name: "不限" })).toHaveAttribute("aria-checked", "false");
    expect(screen.getByLabelText("单轮最大步数")).toHaveValue("120");
  });

  it("Anthropic 连接配置高级折叠与最大输出 Token：默认折叠、非法值自动展开拒绝、留空为 null、合法值回显并提交", async () => {
    const user = userEvent.setup();
    const submitted: SaveProviderProfileInput[] = [];
    const onSaveProfile = vi.fn(async (input: SaveProviderProfileInput) => {
      submitted.push(input);
      return buildSavedStatus(baseStatus, input);
    });

    renderSettings({ initialTab: "providers", onSaveProfile, aboutSlot: null });

    // 编辑已设 8192 的自定义 Anthropic 配置：高级默认折叠，展开后可见认证模式与最大输出 Token。
    await user.click(screen.getByRole("button", { name: "编辑 Anthropic 公司中转" }));
    let dialog = screen.getByRole("dialog", { name: "编辑连接配置：Anthropic 公司中转" });
    let advancedToggle = within(dialog).getByRole("button", { name: /高级选项/ });
    expect(advancedToggle).toHaveAttribute("aria-expanded", "false");
    expect(within(dialog).queryByLabelText("最大输出 Token")).toBeNull();
    await user.click(advancedToggle);
    expect(advancedToggle).toHaveAttribute("aria-expanded", "true");
    expect(within(dialog).getByRole("combobox", { name: "认证模式" })).toBeVisible();
    const maxTokensInput = within(dialog).getByLabelText("最大输出 Token");
    expect(maxTokensInput).toHaveValue("8192");

    // 输入非法值后即使重新折叠高级，点击保存也会自动展开高级并展示校验文案、不发保存请求。
    await user.clear(maxTokensInput);
    await user.type(maxTokensInput, "0");
    await user.click(advancedToggle);
    expect(advancedToggle).toHaveAttribute("aria-expanded", "false");
    await user.click(within(dialog).getByRole("button", { name: "保存配置" }));
    expect(advancedToggle).toHaveAttribute("aria-expanded", "true");
    expect(within(dialog).getByLabelText("最大输出 Token")).toBeVisible();
    expect(within(dialog).getByRole("alert")).toHaveTextContent(
      "最大输出 Token 须为 1 到 1000000 之间的整数",
    );
    expect(submitted).toHaveLength(0);

    const reopenedMaxTokensInput = within(dialog).getByLabelText("最大输出 Token");
    await user.clear(reopenedMaxTokensInput);
    await user.type(reopenedMaxTokensInput, "1000001");
    await user.click(within(dialog).getByRole("button", { name: "保存配置" }));
    expect(within(dialog).getByRole("alert")).toHaveTextContent(
      "最大输出 Token 须为 1 到 1000000 之间的整数",
    );
    expect(submitted).toHaveLength(0);

    // 留空保存提交 null。
    await user.clear(reopenedMaxTokensInput);
    await user.click(within(dialog).getByRole("button", { name: "保存配置" }));
    expect(submitted).toHaveLength(1);
    expect(submitted[0]?.preset).toBe("custom");
    expect(submitted[0]?.custom).toEqual({
      protocol: "anthropic_messages",
      baseUrl: "https://relay.example.com",
      authMode: "bearer",
    });
    expect(submitted[0]?.maxOutputTokens).toBeNull();

    // 再次打开预设 Anthropic：高级默认折叠，展开后只含最大输出 Token，不含认证模式；填写 16384 提交。
    await user.click(screen.getByRole("button", { name: "编辑 Anthropic 官方" }));
    dialog = screen.getByRole("dialog", { name: "编辑连接配置：Anthropic 官方" });
    advancedToggle = within(dialog).getByRole("button", { name: /高级选项/ });
    expect(advancedToggle).toHaveAttribute("aria-expanded", "false");
    await user.click(advancedToggle);
    expect(within(dialog).queryByRole("combobox", { name: "认证模式" })).toBeNull();
    await user.type(within(dialog).getByLabelText("最大输出 Token"), "16384");
    await user.click(within(dialog).getByRole("button", { name: "保存配置" }));
    expect(submitted).toHaveLength(2);
    expect(submitted[1]?.preset).toBe("anthropic");
    expect(submitted[1]?.custom).toBeUndefined();
    expect(submitted[1]?.maxOutputTokens).toBe(16384);
  });

  it("连接配置弹窗支持点选首选模型，且同步模型、清除密钥、快速启用与保存安全策略失败时均内联报错并保留草稿可重试", async () => {
    const user = userEvent.setup();
    const submittedProfiles: SaveProviderProfileInput[] = [];
    const onSaveProfile = vi.fn(async (input: SaveProviderProfileInput) => {
      submittedProfiles.push(input);
      return buildSavedStatus(baseStatus, input);
    });
    const onSyncModels = vi.fn().mockResolvedValue({ models: ["claude-sonnet-4-5"] });
    const onSelectActiveModel = vi.fn().mockResolvedValue(undefined);
    const onSaveSecurityPolicy = vi.fn().mockResolvedValue(undefined);

    renderSettings({
      initialTab: "providers",
      onSaveProfile,
      onSyncModels,
      onSelectActiveModel,
      onSaveSecurityPolicy,
      aboutSlot: null,
    });

    // 1. 在弹窗模型列表点选自定义模型切换 preferredModel 并提交，验证 payload 携带所选首选模型。
    await user.click(screen.getByRole("button", { name: "编辑 Anthropic 官方" }));
    let dialog = screen.getByRole("dialog", { name: "编辑连接配置：Anthropic 官方" });
    await user.click(within(dialog).getByRole("button", { name: /^claude-custom-preview/ }));
    await user.click(within(dialog).getByRole("button", { name: "保存配置" }));
    expect(submittedProfiles).toHaveLength(1);
    expect(submittedProfiles[0]?.preferredModel).toBe("claude-custom-preview");
    expect(screen.queryByRole("dialog")).toBeNull();

    // 2. 弹窗内同步模型拒绝与清除密钥拒绝均在弹窗底栏展示 role=alert 且不关闭弹窗。
    await user.click(screen.getByRole("button", { name: "编辑 Anthropic 官方" }));
    dialog = screen.getByRole("dialog", { name: "编辑连接配置：Anthropic 官方" });
    onSyncModels.mockRejectedValueOnce({
      code: "PROVIDER_ERROR",
      message: "上游 /v1/models 返回 502",
      retryable: true,
    });
    await user.click(within(dialog).getByRole("button", { name: "同步模型" }));
    expect(await within(dialog).findByRole("alert")).toHaveTextContent("上游 /v1/models 返回 502");
    expect(screen.getByRole("dialog", { name: "编辑连接配置：Anthropic 官方" })).toBeInTheDocument();

    onSaveProfile.mockRejectedValueOnce({
      code: "CREDENTIAL_ERROR",
      message: "钥匙串拒绝清除密钥",
      retryable: false,
    });
    await user.click(within(dialog).getByRole("button", { name: "清除" }));
    expect(await within(dialog).findByRole("alert")).toHaveTextContent("钥匙串拒绝清除密钥");
    expect(screen.getByRole("dialog", { name: "编辑连接配置：Anthropic 官方" })).toBeInTheDocument();
    await user.click(within(dialog).getByRole("button", { name: "取消" }));

    // 3. 列表“启用”快速切换激活模型失败时展示页面级 role=alert。
    onSelectActiveModel.mockRejectedValueOnce({
      code: "STORAGE_ERROR",
      message: "写入激活模型失败",
      retryable: false,
    });
    const activateButtons = screen.getAllByRole("button", { name: "启用" });
    await user.click(activateButtons[0] as HTMLElement);
    expect(await screen.findByRole("alert")).toHaveTextContent("写入激活模型失败");

    // 4. 安全策略保存失败时展示内联 role=alert 并保留未保存草稿，重试成功后保存持久化。
    await user.click(screen.getByRole("tab", { name: "安全与权限" }));
    await pickCustomSelectOption(user, "写入文件（file_write）", "允许（工作区内）");
    onSaveSecurityPolicy.mockRejectedValueOnce({
      code: "STORAGE_ERROR",
      message: "policy.json 写入失败",
      retryable: false,
    });
    await user.click(screen.getByRole("button", { name: "保存安全策略" }));
    expect(await screen.findByRole("alert")).toHaveTextContent("policy.json 写入失败");
    expect(screen.getByRole("combobox", { name: "写入文件（file_write）" })).toHaveTextContent(
      "允许（工作区内）",
    );

    await user.click(screen.getByRole("button", { name: "保存安全策略" }));
    expect(await screen.findByRole("status")).toHaveTextContent("安全策略已持久化保存");
  });

  it("服务商预设主表单布局、不支持列模型提示、编辑自定义改主机校验与无密钥自动清除", async () => {
    const user = userEvent.setup();
    const submitted: SaveProviderProfileInput[] = [];
    const onSaveProfile = vi.fn(async (input: SaveProviderProfileInput) => {
      submitted.push(input);
      return buildSavedStatus(baseStatus, input);
    });

    renderSettings({ initialTab: "providers", onSaveProfile, aboutSlot: null });

    // 1. 新建弹窗首行“服务商”列出 7 个预设 + 末项“自定义”，默认选第一项且预填名称。
    await user.click(screen.getByRole("button", { name: "新增配置" }));
    let dialog = screen.getByRole("dialog", { name: "新增连接配置" });
    const presetTrigger = within(dialog).getByRole("combobox", { name: "服务商" });
    expect(presetTrigger).toHaveTextContent("Anthropic");
    expect(within(dialog).getByLabelText("配置名称")).toHaveValue("Anthropic");
    expect(within(dialog).queryByRole("combobox", { name: "接口类型" })).toBeNull();
    expect(within(dialog).queryByLabelText("Base URL")).toBeNull();
    expect(within(dialog).queryByRole("button", { name: "清除" })).toBeNull();
    expect(within(dialog).queryByText("钥匙串状态")).toBeNull();
    expect(within(dialog).queryByText("会话状态模式")).toBeNull();
    expect(within(dialog).queryByText("系统提示词角色")).toBeNull();
    expect(within(dialog).queryByText("输出上限字段")).toBeNull();

    await user.click(presetTrigger);
    const presetOptions = within(screen.getByRole("listbox"))
      .getAllByRole("option")
      .map((el) => el.textContent);
    expect(presetOptions).toEqual([
      "Anthropic",
      "OpenAI",
      "DeepSeek",
      "OpenRouter",
      "Moonshot（Kimi）",
      "智谱",
      "通义（DashScope）",
      "自定义",
    ]);

    // 2. 切到 DeepSeek 预设：不渲染高级区，支持同步模型。
    await user.click(within(screen.getByRole("listbox")).getByRole("option", { name: "DeepSeek" }));
    expect(within(dialog).getByLabelText("配置名称")).toHaveValue("DeepSeek");
    expect(within(dialog).queryByRole("button", { name: /高级选项/ })).toBeNull();
    expect(within(dialog).getByRole("button", { name: "同步模型" })).toBeVisible();

    // 3. 切到智谱预设：不渲染高级区、无同步按钮并显示不支持列模型说明，预置 glm-5.4。
    await pickCustomSelectOption(user, "服务商", "智谱");
    expect(within(dialog).getByLabelText("配置名称")).toHaveValue("智谱");
    expect(within(dialog).queryByRole("button", { name: /高级选项/ })).toBeNull();
    expect(within(dialog).queryByRole("button", { name: "同步模型" })).toBeNull();
    expect(
      within(dialog).getByText("该服务商未提供模型列表接口，已预置常用模型，可手动添加"),
    ).toBeVisible();
    expect(within(dialog).getByRole("list", { name: "模型列表" })).toHaveTextContent("glm-5.4");
    await user.click(within(dialog).getByRole("button", { name: "取消" }));

    // 4. 编辑已存密钥自定义配置改主机未填新密钥 -> 内联提示并拦截提交，填入新密钥后放行。
    await user.click(screen.getByRole("button", { name: "编辑 OpenAI Chat 网关" }));
    dialog = screen.getByRole("dialog", { name: "编辑连接配置：OpenAI Chat 网关" });
    const urlInput = within(dialog).getByLabelText("Base URL");
    await user.clear(urlInput);
    await user.type(urlInput, "https://other-gateway.example.com");
    expect(
      within(dialog).getByText("修改服务地址的主机后须重新填写或清除 API 密钥"),
    ).toBeVisible();

    await user.click(within(dialog).getByRole("button", { name: "保存配置" }));
    expect(within(dialog).getByRole("alert")).toHaveTextContent(
      "修改服务地址的主机后须重新填写或清除 API 密钥",
    );
    expect(submitted).toHaveLength(0);

    await user.type(within(dialog).getByLabelText("API 密钥"), "sk-new-host-key");
    await user.click(within(dialog).getByRole("button", { name: "保存配置" }));
    expect(submitted).toHaveLength(1);
    expect(submitted[0]?.apiKey).toBe("sk-new-host-key");
    expect(submitted[0]?.custom?.baseUrl).toBe("https://other-gateway.example.com");
    expect(screen.queryByRole("dialog")).toBeNull();

    // 5. 编辑未存密钥自定义配置改主机未填新密钥 -> 允许保存且自动带 clearApiKey: true。
    await user.click(screen.getByRole("button", { name: "编辑 Anthropic 公司中转" }));
    dialog = screen.getByRole("dialog", { name: "编辑连接配置：Anthropic 公司中转" });
    const relayUrlInput = within(dialog).getByLabelText("Base URL");
    await user.clear(relayUrlInput);
    await user.type(relayUrlInput, "https://relay-v2.example.com");
    await user.click(within(dialog).getByRole("button", { name: "保存配置" }));
    expect(submitted).toHaveLength(2);
    expect(submitted[1]?.clearApiKey).toBe(true);
    expect(submitted[1]?.apiKey).toBeUndefined();
    expect(screen.queryByRole("dialog")).toBeNull();
  });

  it("保存后按需同步反馈：进行中/成功条数/失败 role=alert/无密钥或不支持列模型与只改名不调用/stale 不覆写", async () => {
    const user = userEvent.setup();
    let resolveFirstRefresh!: (outcome: RefreshProviderModelsOutcome) => void;
    const onSaveProfile = vi.fn(async (input: SaveProviderProfileInput) =>
      buildSavedStatus(baseStatus, input),
    );
    const onRefreshModels = vi.fn(
      () =>
        new Promise<RefreshProviderModelsOutcome>((resolve) => {
          resolveFirstRefresh = resolve;
        }),
    );

    renderSettings({
      initialTab: "providers",
      onSaveProfile,
      onRefreshModels,
      aboutSlot: null,
    });

    // 1. 新建 DeepSeek 预设并填密钥保存 -> 显示“正在同步模型…”并触发一次刷新，成功后显示同步条数。
    await user.click(screen.getByRole("button", { name: "新增配置" }));
    let dialog = screen.getByRole("dialog", { name: "新增连接配置" });
    await pickCustomSelectOption(user, "服务商", "DeepSeek");
    await user.type(within(dialog).getByLabelText("API 密钥"), "sk-deepseek-1");
    await user.click(within(dialog).getByRole("button", { name: "保存配置" }));

    expect(screen.queryByRole("dialog")).toBeNull();
    expect(screen.getByRole("status")).toHaveTextContent("连接配置已保存，正在同步模型…");
    expect(onRefreshModels).toHaveBeenCalledTimes(1);
    expect(onRefreshModels).toHaveBeenCalledWith("deepseek-1");

    const refreshedStatus = buildSavedStatus(baseStatus, {
      id: "deepseek-1",
      name: "DeepSeek",
      preset: "deepseek",
      syncedModels: ["deepseek-chat", "deepseek-reasoner"],
      customModels: [],
      apiKey: "sk-deepseek-1",
    });
    resolveFirstRefresh({ status: "updated", runtimeStatus: refreshedStatus });
    expect(await screen.findByRole("status")).toHaveTextContent("连接配置已保存，已同步 2 个模型");

    // 2. 新建 DeepSeek 预设不填密钥 -> 不调用刷新，仅显示“连接配置已保存”。
    await user.click(screen.getByRole("button", { name: "新增配置" }));
    dialog = screen.getByRole("dialog", { name: "新增连接配置" });
    await pickCustomSelectOption(user, "服务商", "DeepSeek");
    await user.click(within(dialog).getByRole("button", { name: "保存配置" }));
    expect(onRefreshModels).toHaveBeenCalledTimes(1);
    expect(screen.getByRole("status")).toHaveTextContent("连接配置已保存");

    // 3. 新建智谱预设填密钥（supportsModelListing: false）-> 不调用刷新，仅显示“连接配置已保存”。
    await user.click(screen.getByRole("button", { name: "新增配置" }));
    dialog = screen.getByRole("dialog", { name: "新增连接配置" });
    await pickCustomSelectOption(user, "服务商", "智谱");
    await user.type(within(dialog).getByLabelText("API 密钥"), "sk-zhipu-1");
    await user.click(within(dialog).getByRole("button", { name: "保存配置" }));
    expect(onRefreshModels).toHaveBeenCalledTimes(1);
    expect(screen.getByRole("status")).toHaveTextContent("连接配置已保存");

    // 4. 编辑已有配置只改名 -> 不调用刷新。
    await user.click(screen.getByRole("button", { name: "编辑 Anthropic 官方" }));
    dialog = screen.getByRole("dialog", { name: "编辑连接配置：Anthropic 官方" });
    const nameInput = within(dialog).getByLabelText("配置名称");
    await user.clear(nameInput);
    await user.type(nameInput, "Anthropic 改名");
    await user.click(within(dialog).getByRole("button", { name: "保存配置" }));
    expect(onRefreshModels).toHaveBeenCalledTimes(1);
    expect(screen.getByRole("status")).toHaveTextContent("连接配置已保存");

    // 5. 刷新失败 -> 展示 role=alert 且配置仍在列表中。
    onRefreshModels.mockResolvedValueOnce({
      status: "error",
      error: { code: "PROVIDER_ERROR", message: "HTTP 401 未授权", retryable: false },
    });
    await user.click(screen.getByRole("button", { name: "编辑 Anthropic 官方" }));
    dialog = screen.getByRole("dialog", { name: "编辑连接配置：Anthropic 官方" });
    await user.type(within(dialog).getByLabelText("API 密钥"), "sk-ant-bad");
    await user.click(within(dialog).getByRole("button", { name: "保存配置" }));
    expect(onRefreshModels).toHaveBeenCalledTimes(2);
    expect(await screen.findByRole("alert")).toHaveTextContent(
      "连接配置已保存，但模型同步失败：HTTP 401 未授权。可编辑该配置重试同步或手动添加模型",
    );
    expect(screen.getByText("Anthropic 官方")).toBeVisible();

    // 6. 过期刷新返回 { status: "stale" } 时不覆盖页面反馈。
    onRefreshModels.mockResolvedValueOnce({ status: "stale" });
    await user.click(screen.getByRole("button", { name: "编辑 Anthropic 官方" }));
    dialog = screen.getByRole("dialog", { name: "编辑连接配置：Anthropic 官方" });
    await user.type(within(dialog).getByLabelText("API 密钥"), "sk-ant-stale-check");
    await user.click(within(dialog).getByRole("button", { name: "保存配置" }));
    expect(screen.queryByRole("alert")).toBeNull();
    expect(screen.getByRole("status")).toHaveTextContent("连接配置已保存，正在同步模型…");
  });

  it("编辑已存密钥自定义配置改主机后先点击行内清除再保存：清除仅传原地址快照，随后直接保存提交新地址与 clearApiKey", async () => {
    const user = userEvent.setup();
    const submitted: SaveProviderProfileInput[] = [];
    const onSaveProfile = vi.fn(async (input: SaveProviderProfileInput) => {
      submitted.push(input);
      return buildSavedStatus(baseStatus, input);
    });

    renderSettings({ initialTab: "providers", onSaveProfile, aboutSlot: null });

    await user.click(screen.getByRole("button", { name: "编辑 OpenAI Chat 网关" }));
    const dialog = screen.getByRole("dialog", { name: "编辑连接配置：OpenAI Chat 网关" });
    const urlInput = within(dialog).getByLabelText("Base URL");
    await user.clear(urlInput);
    await user.type(urlInput, "https://migrated-gateway.example.com");

    // 未填新密钥直接提交被前端拦截且不发请求。
    await user.click(within(dialog).getByRole("button", { name: "保存配置" }));
    expect(within(dialog).getByRole("alert")).toHaveTextContent(
      "修改服务地址的主机后须重新填写或清除 API 密钥",
    );
    expect(submitted).toHaveLength(0);

    // 点击行内“清除”：仅按原 liveProfile 快照发送原地址与 clearApiKey: true，不泄露未保存新地址。
    await user.click(within(dialog).getByRole("button", { name: "清除" }));
    expect(submitted).toHaveLength(1);
    expect(submitted[0]).toMatchObject({
      id: "chat-gateway",
      preset: "custom",
      custom: {
        protocol: "openai_chat_completions",
        baseUrl: "https://chat-gw.example.com",
      },
      clearApiKey: true,
    });
    expect("apiKey" in (submitted[0] ?? {})).toBe(false);
    expect(within(dialog).queryByRole("alert")).toBeNull();
    expect(within(dialog).getByLabelText("API 密钥")).toHaveAttribute("placeholder", "输入 API 密钥");
    expect(within(dialog).queryByRole("button", { name: "清除" })).toBeNull();
    expect(within(dialog).getByLabelText("Base URL")).toHaveValue(
      "https://migrated-gateway.example.com",
    );

    // 清除后不填新密钥直接保存：成功提交新地址并自动附带 clearApiKey: true，弹窗关闭。
    await user.click(within(dialog).getByRole("button", { name: "保存配置" }));
    expect(submitted).toHaveLength(2);
    expect(submitted[1]).toMatchObject({
      id: "chat-gateway",
      preset: "custom",
      custom: {
        protocol: "openai_chat_completions",
        baseUrl: "https://migrated-gateway.example.com",
      },
      clearApiKey: true,
    });
    expect("apiKey" in (submitted[1] ?? {})).toBe(false);
    expect(screen.queryByRole("dialog")).toBeNull();
  });

  it("高级折叠区内认证模式与流式用量统计 Select 交互切换后正确写入保存载荷", async () => {
    const user = userEvent.setup();
    const submitted: SaveProviderProfileInput[] = [];
    const onSaveProfile = vi.fn(async (input: SaveProviderProfileInput) => {
      submitted.push(input);
      return buildSavedStatus(baseStatus, input);
    });

    renderSettings({ initialTab: "providers", onSaveProfile, aboutSlot: null });

    // 1. 自定义 Anthropic 展开高级并切换认证模式为 Bearer Token 后保存。
    await user.click(screen.getByRole("button", { name: "新增配置" }));
    let dialog = screen.getByRole("dialog", { name: "新增连接配置" });
    await pickCustomSelectOption(user, "服务商", "自定义");
    await user.type(within(dialog).getByLabelText("配置名称"), "自定义 Anthropic Bearer");
    await user.type(within(dialog).getByLabelText("Base URL"), "https://ant-custom.example.com");
    await user.click(within(dialog).getByRole("button", { name: /高级选项/ }));
    await pickCustomSelectOption(user, "认证模式", "Bearer Token");
    await user.click(within(dialog).getByRole("button", { name: "保存配置" }));

    expect(submitted).toHaveLength(1);
    expect(submitted[0]?.custom).toEqual({
      protocol: "anthropic_messages",
      baseUrl: "https://ant-custom.example.com",
      authMode: "bearer",
    });
    expect(screen.queryByRole("dialog")).toBeNull();

    // 2. 自定义 OpenAI Chat 展开高级并将流式用量统计从默认“开启”切换为“关闭”后保存。
    await user.click(screen.getByRole("button", { name: "新增配置" }));
    dialog = screen.getByRole("dialog", { name: "新增连接配置" });
    await pickCustomSelectOption(user, "服务商", "自定义");
    await user.type(within(dialog).getByLabelText("配置名称"), "自定义 Chat 关用量");
    await pickCustomSelectOption(user, "接口类型", "OpenAI Chat Completions");
    await user.type(within(dialog).getByLabelText("Base URL"), "https://chat-custom.example.com");
    await user.click(within(dialog).getByRole("button", { name: /高级选项/ }));
    expect(within(dialog).getByRole("combobox", { name: "流式用量统计" })).toHaveTextContent("开启");
    await pickCustomSelectOption(user, "流式用量统计", "关闭");
    expect(within(dialog).getByRole("combobox", { name: "流式用量统计" })).toHaveTextContent("关闭");
    await user.click(within(dialog).getByRole("button", { name: "保存配置" }));

    expect(submitted).toHaveLength(2);
    expect(submitted[1]?.custom).toEqual({
      protocol: "openai_chat_completions",
      baseUrl: "https://chat-custom.example.com",
      includeUsage: false,
    });
    expect(screen.queryByRole("dialog")).toBeNull();

    // 3. 编辑自定义 OpenAI Chat 将流式用量统计切到关闭再切回开启保存：不传 includeUsage。
    await user.click(screen.getByRole("button", { name: "编辑 OpenAI Chat 网关" }));
    dialog = screen.getByRole("dialog", { name: "编辑连接配置：OpenAI Chat 网关" });
    await user.click(within(dialog).getByRole("button", { name: /高级选项/ }));
    await pickCustomSelectOption(user, "流式用量统计", "关闭");
    await pickCustomSelectOption(user, "流式用量统计", "开启");
    await user.click(within(dialog).getByRole("button", { name: "保存配置" }));

    expect(submitted).toHaveLength(3);
    expect(submitted[2]?.custom).toEqual({
      protocol: "openai_chat_completions",
      baseUrl: "https://chat-gw.example.com",
    });
    expect("includeUsage" in (submitted[2]?.custom ?? {})).toBe(false);
  });
});
