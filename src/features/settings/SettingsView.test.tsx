import { act, render, screen, within } from "@testing-library/react";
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
  const onTestModel =
    overrides?.onTestModel ??
    vi.fn(async (input) => ({ model: input.model, latencyMs: 128 }));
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
      onTestModel={onTestModel}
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
    onTestModel,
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

    // 切到“模型广场”Tab，校验同协议多服务商卡片、展开模型并点选切换当前模型。
    await user.click(within(nav).getByRole("tab", { name: "模型广场" }));
    expect(screen.getByRole("heading", { level: 1, name: "模型广场" })).toBeInTheDocument();
    expect(screen.getByText("Anthropic 官方")).toBeVisible();
    expect(screen.getByText("Anthropic 公司中转")).toBeVisible();
    expect(screen.getByText("OpenAI Chat 网关")).toBeVisible();

    await user.click(screen.getByRole("button", { name: "展开 Anthropic 公司中转 模型列表" }));
    const relayCard = screen.getByRole("article", { name: "Anthropic 公司中转" });
    await user.click(within(relayCard).getByRole("button", { name: "claude-sonnet-4-5" }));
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
    const searchedThemeGroup = screen.getByRole("radiogroup", { name: "主题外观" });
    expect(searchedThemeGroup).toBeVisible();
    await user.click(within(searchedThemeGroup).getByRole("radio", { name: "浅色" }));
    expect(onThemeChange).toHaveBeenCalledWith("light");

    // 搜索空态提示词“禁用路径”与“高危终端命令拦截”均须精准命中对应真实分组，不得误空。
    await user.clear(searchInput);
    await user.type(searchInput, "禁用路径");
    expect(screen.getByText("禁止访问的路径")).toBeVisible();
    expect(screen.getByLabelText("新增禁止访问路径")).toBeVisible();

    await user.clear(searchInput);
    await user.type(searchInput, "始终开启");
    expect(screen.getByText("高危终端命令拦截")).toBeVisible();

    // 搜索模型名“deepseek”命中 OpenAI Chat 网关配置，不暴露不匹配分类。
    await user.clear(searchInput);
    await user.type(searchInput, "deepseek");
    expect(screen.getByText("OpenAI Chat 网关")).toBeVisible();
    expect(screen.queryByRole("radiogroup", { name: "主题外观" })).not.toBeInTheDocument();

    // 点击“查看全部”退出搜索并跳入“模型广场”分类。
    await user.click(screen.getByRole("button", { name: "进入模型广场分类" }));
    expect(searchInput).toHaveValue("");
    expect(screen.getByRole("heading", { level: 1, name: "模型广场" })).toBeInTheDocument();

    // 切到“通用”修改未保存的步数草稿，切换 Tab 后返回仍保留未保存草稿。
    await user.click(screen.getByRole("tab", { name: "通用" }));
    await user.click(screen.getByRole("switch", { name: "不限" }));
    await user.type(screen.getByLabelText("单轮步数上限"), "35");
    await user.click(screen.getByRole("tab", { name: "安全与权限" }));
    await user.click(screen.getByRole("tab", { name: "通用" }));
    expect(screen.getByLabelText("单轮步数上限")).toHaveValue("35");
    await user.click(screen.getByRole("tab", { name: "安全与权限" }));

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
    let editorDialog = screen.getByRole("dialog", { name: "编辑服务商：Anthropic 官方" });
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
    expect(screen.getByRole("status")).toHaveTextContent("配置已保存");

    // 重新打开编辑弹窗，传入新密钥保存后弹窗自动关闭并按需调用一次 refresh_provider_models。
    await user.click(screen.getByRole("button", { name: "编辑 Anthropic 官方" }));
    editorDialog = screen.getByRole("dialog", { name: "编辑服务商：Anthropic 官方" });
    await user.type(within(editorDialog).getByLabelText("API 密钥"), "sk-ant-new-secret-999");
    await user.click(within(editorDialog).getByRole("button", { name: "保存配置" }));

    expect(submitted[1]?.apiKey).toBe("sk-ant-new-secret-999");
    expect(onRefreshModels).toHaveBeenCalledTimes(1);
    expect(onRefreshModels).toHaveBeenCalledWith("ant-main");
    expect(screen.queryByRole("dialog")).toBeNull();
    expect(await screen.findByRole("status")).toHaveTextContent("配置已保存，已同步 2 个模型");

    await user.click(screen.getByRole("button", { name: "编辑 Anthropic 官方" }));
    editorDialog = screen.getByRole("dialog", { name: "编辑服务商：Anthropic 官方" });
    expect((within(editorDialog).getByLabelText("API 密钥") as HTMLInputElement).value).toBe("");

    // 点击行内“清除”按钮仅传 clearApiKey 而不传 apiKey，弹窗保持打开，占位切为“输入 API 密钥”且“清除”按钮消失。
    await user.click(within(editorDialog).getByRole("button", { name: "清除" }));
    expect(submitted[2]).toMatchObject({
      id: "ant-main",
      preset: "anthropic",
      clearApiKey: true,
    });
    expect("apiKey" in (submitted[2] ?? {})).toBe(false);
    expect(within(editorDialog).getByRole("status")).toHaveTextContent("已清除密钥");
    expect(within(editorDialog).getByLabelText("API 密钥")).toHaveAttribute(
      "placeholder",
      "输入 API 密钥",
    );
    expect(within(editorDialog).queryByRole("button", { name: "清除" })).toBeNull();
    await user.click(within(editorDialog).getByRole("button", { name: "取消" }));
    expect(screen.queryByRole("dialog")).toBeNull();

    // 在已配密钥的自定义配置上提交非法 Base URL：报错时弹窗保持打开、展示 role=alert 且保留既有占位与清除按钮。
    await user.click(screen.getByRole("button", { name: "编辑 OpenAI Chat 网关" }));
    editorDialog = screen.getByRole("dialog", { name: "编辑服务商：OpenAI Chat 网关" });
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
    await user.click(screen.getByRole("button", { name: "删除 Anthropic 公司中转" }));
    expect(onDeleteProfile).not.toHaveBeenCalled();
    let confirmDialog = screen.getByRole("dialog", { name: "删除服务商" });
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
    await user.click(screen.getByRole("button", { name: "删除 Anthropic 公司中转" }));
    confirmDialog = screen.getByRole("dialog", { name: "删除服务商" });
    await user.click(within(confirmDialog).getByRole("button", { name: "确认删除" }));
    expect(await within(confirmDialog).findByRole("alert")).toHaveTextContent("钥匙串清理失败");

    await user.click(within(confirmDialog).getByRole("button", { name: "确认删除" }));
    expect(onDeleteProfile).toHaveBeenCalledWith("ant-relay");
    expect(screen.queryByRole("dialog")).toBeNull();
    expect(screen.getByRole("status")).toHaveTextContent("已删除服务商并清除密钥");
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

    await user.click(screen.getByRole("button", { name: "添加服务商" }));
    const dialog = screen.getByRole("dialog", { name: "添加服务商" });
    await pickCustomSelectOption(user, "服务商", "自定义");
    expect(within(dialog).getByLabelText("配置名称")).toHaveValue("");
    expect(within(dialog).getByLabelText("Base URL")).toHaveAttribute(
      "placeholder",
      "https://api.example.com",
    );
    await user.type(within(dialog).getByLabelText("配置名称"), "OpenAI Chat 备用");
    await pickCustomSelectOption(user, "接口类型", "OpenAI Chat Completions");

    // 自定义 OpenAI Chat 的高级区默认折叠，展开后仅含“流式用量统计”开关，无“系统提示词角色”与“输出上限字段”。
    const advancedToggle = within(dialog).getByRole("button", { name: /高级选项/ });
    expect(advancedToggle).toHaveAttribute("aria-expanded", "false");
    expect(within(dialog).queryByRole("switch", { name: "流式用量统计" })).toBeNull();
    await user.click(advancedToggle);
    expect(advancedToggle).toHaveAttribute("aria-expanded", "true");
    expect(within(dialog).queryByRole("combobox", { name: "系统提示词角色" })).toBeNull();
    expect(within(dialog).queryByRole("combobox", { name: "输出上限字段" })).toBeNull();
    expect(within(dialog).getByRole("switch", { name: "流式用量统计" })).toBeVisible();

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

  it("安全与权限支持五工具分段器即时保存、折叠高危基线、弹窗内自定义规则约束（含 Esc 优先关 Select）与紧凑禁用路径 Tag 流", async () => {
    const user = userEvent.setup();
    let currentPolicy: SecurityPolicyDto = { ...basePolicy };
    const savedPolicies: SaveSecurityPolicyInput[] = [];
    const rerenderHolder: { current: (next: SecurityPolicyDto) => void } = {
      current: () => undefined,
    };
    const onSaveSecurityPolicy = vi.fn(async (input: SaveSecurityPolicyInput) => {
      savedPolicies.push(input);
      currentPolicy = { ...currentPolicy, ...input };
      rerenderHolder.current(currentPolicy);
    });

    const rendered = renderSettings({
      initialTab: "security",
      securityPolicy: currentPolicy,
      onSaveSecurityPolicy,
      aboutSlot: null,
    });
    rerenderHolder.current = (next) => {
      rendered.rerender(
        <SettingsView
          theme="system"
          onThemeChange={vi.fn()}
          isDesktop
          platform="windows"
          initialTab="security"
          runtimeStatus={baseStatus}
          securityPolicy={next}
          onSaveProfile={vi.fn().mockResolvedValue(baseStatus)}
          onDeleteProfile={vi.fn().mockResolvedValue(undefined)}
          onSyncModels={vi.fn().mockResolvedValue({ models: [] })}
          onSelectActiveModel={vi.fn().mockResolvedValue(undefined)}
          onSaveSecurityPolicy={onSaveSecurityPolicy}
          aboutSlot={null}
        />,
      );
    };

    // 页面无底部常驻“保存安全策略”按钮。
    expect(screen.queryByRole("button", { name: "保存安全策略" })).toBeNull();

    // 高危终端命令拦截默认收折为单行，点击展开可见拦截范围。
    const baselineToggle = screen.getByRole("button", { name: /高危终端命令拦截/ });
    expect(baselineToggle).toHaveAttribute("aria-expanded", "false");
    await user.click(baselineToggle);
    expect(baselineToggle).toHaveAttribute("aria-expanded", "true");
    expect(screen.getByText(/自动拦截根目录递归删除/)).toBeVisible();

    // 切换内置工具权限分段器立即触发自动保存。
    await user.click(
      within(screen.getByRole("radiogroup", { name: "写入文件" })).getByRole("radio", {
        name: "询问",
      }),
    );
    await user.click(
      within(screen.getByRole("radiogroup", { name: "编辑文件" })).getByRole("radio", {
        name: "拒绝",
      }),
    );
    await vi.waitFor(() => {
      expect(savedPolicies).toHaveLength(2);
    });
    expect(savedPolicies[1]?.builtinDefaults).toEqual({
      fileRead: "allow",
      fileList: "allow",
      fileWrite: "ask",
      fileEdit: "deny",
      terminalExec: "allow",
    });

    // 新增自定义规则：打开模态对话框，测 allow 约束与 Esc 优先关闭 Select 不关对话框。
    await user.click(screen.getByRole("button", { name: "添加规则" }));
    const ruleDialog = screen.getByRole("dialog", { name: "添加自定义规则" });

    // 留空“原因说明”直接提交应在弹窗底栏展示 role=alert 校验报错且不关闭弹窗。
    await user.click(within(ruleDialog).getByRole("button", { name: "保存规则" }));
    const ruleValidationAlert = within(ruleDialog).getByRole("alert");
    expect(ruleValidationAlert).toHaveTextContent("规则说明不能为空");
    expect(screen.getByRole("dialog", { name: "添加自定义规则" })).toBeInTheDocument();

    await user.click(
      within(within(ruleDialog).getByRole("radiogroup", { name: "策略动作" })).getByRole("radio", {
        name: "允许",
      }),
    );

    // 验证 Esc 优先关闭目标工具下拉而不是关闭规则对话框。
    await user.click(within(ruleDialog).getByRole("combobox", { name: "目标工具" }));
    expect(within(screen.getByRole("listbox")).queryByRole("option", { name: "全部工具" })).toBeNull();
    await user.keyboard("{Escape}");
    expect(screen.queryByRole("listbox")).toBeNull();
    expect(screen.getByRole("dialog", { name: "添加自定义规则" })).toBeInTheDocument();

    await user.click(within(ruleDialog).getByRole("combobox", { name: "目标工具" }));
    await user.click(within(screen.getByRole("listbox")).getByRole("option", { name: "终端命令" }));

    // 允许规则的作用范围分段器不包含“工作区外”。
    const boundaryGroup = within(ruleDialog).getByRole("radiogroup", { name: "作用范围" });
    expect(within(boundaryGroup).queryByRole("radio", { name: "工作区外" })).toBeNull();

    expect(within(ruleDialog).getByLabelText("命令模式")).toBeVisible();
    await user.type(within(ruleDialog).getByLabelText("命令模式"), "cargo test*");
    await user.type(within(ruleDialog).getByLabelText("原因说明"), "允许运行本地测试{enter}");
    await vi.waitFor(() => {
      expect(screen.queryByRole("dialog")).toBeNull();
    });
    expect(screen.getByText(/允许运行本地测试/)).toBeInTheDocument();

    // 禁止访问的路径紧凑 Tag 流：新增一条、移除一条、再点击“恢复默认”回到 9 条，每步自动保存。
    const deniedInput = screen.getByLabelText("新增禁止访问路径");
    await user.type(deniedInput, "**/*.secret");
    await user.click(screen.getByRole("button", { name: "添加" }));
    const deniedList = screen.getByRole("list", { name: "禁止访问路径列表" });
    expect(within(deniedList).getByText("**/*.secret")).toBeInTheDocument();

    await user.click(screen.getByRole("button", { name: "移除禁用路径 **/*.pem" }));
    expect(within(deniedList).queryByText("**/*.pem")).toBeNull();

    await user.click(screen.getByRole("button", { name: "恢复默认" }));
    expect(within(deniedList).getAllByRole("listitem")).toHaveLength(9);

    const latestSaved = savedPolicies.at(-1);
    expect(latestSaved?.customRules).toHaveLength(2);
    expect(latestSaved?.deniedPathPatterns).toHaveLength(9);
    expect("enableHighRiskCommandBaseline" in (latestSaved ?? {})).toBe(false);
    expect(screen.queryByText("已保存")).toBeNull();
    expect(screen.queryByText("保存中…")).toBeNull();
  });

  it("自定义规则弹窗支持取消丢弃草稿、删除靠前规则后编辑后续规则且不覆写错位，且快速连点按最新快照串行落盘", async () => {
    const user = userEvent.setup();
    const savedPolicies: SaveSecurityPolicyInput[] = [];
    let currentPolicy: SecurityPolicyDto = {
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

    const holdFirst: { resolve: (() => void) | null } = { resolve: null };
    let holdNextCall = false;
    const rerenderHolder: { current: (next: SecurityPolicyDto) => void } = {
      current: () => undefined,
    };
    const onSaveSecurityPolicy = vi.fn(async (input: SaveSecurityPolicyInput) => {
      savedPolicies.push(input);
      if (holdNextCall) {
        holdNextCall = false;
        await new Promise<void>((resolve) => {
          holdFirst.resolve = resolve;
        });
      }
      currentPolicy = { ...currentPolicy, ...input };
      rerenderHolder.current(currentPolicy);
    });

    const rendered = renderSettings({
      initialTab: "security",
      securityPolicy: currentPolicy,
      onSaveSecurityPolicy,
      aboutSlot: null,
    });
    rerenderHolder.current = (next) => {
      rendered.rerender(
        <SettingsView
          theme="system"
          onThemeChange={vi.fn()}
          isDesktop
          platform="windows"
          initialTab="security"
          runtimeStatus={baseStatus}
          securityPolicy={next}
          onSaveProfile={vi.fn().mockResolvedValue(baseStatus)}
          onDeleteProfile={vi.fn().mockResolvedValue(undefined)}
          onSyncModels={vi.fn().mockResolvedValue({ models: [] })}
          onSelectActiveModel={vi.fn().mockResolvedValue(undefined)}
          onSaveSecurityPolicy={onSaveSecurityPolicy}
          aboutSlot={null}
        />,
      );
    };

    // 先打开编辑 rule-1 修改说明后取消，原规则说明保持不变且不触发保存。
    await user.click(screen.getByRole("button", { name: "编辑规则 rule-1" }));
    const canceledDialog = screen.getByRole("dialog", { name: "编辑规则：rule-1" });
    await user.clear(within(canceledDialog).getByLabelText("原因说明"));
    await user.type(within(canceledDialog).getByLabelText("原因说明"), "未保存的草稿");
    await user.click(within(canceledDialog).getByRole("button", { name: "取消" }));
    expect(screen.queryByRole("dialog")).toBeNull();
    expect(screen.getByText(/修改文档前确认/)).toBeInTheDocument();
    expect(savedPolicies).toHaveLength(0);

    // 删除第 1 条规则（rule-0）后再编辑 rule-1 并保存，顺序与内容无错位。
    await user.click(screen.getByRole("button", { name: "删除规则 rule-0" }));
    await vi.waitFor(() => {
      expect(savedPolicies).toHaveLength(1);
    });
    await user.click(screen.getByRole("button", { name: "编辑规则 rule-1" }));
    const editDialog = screen.getByRole("dialog", { name: "编辑规则：rule-1" });
    const reasonInput = within(editDialog).getByLabelText("原因说明");
    await user.clear(reasonInput);
    await user.type(reasonInput, "修改文档前必须二次确认");
    await user.click(within(editDialog).getByRole("button", { name: "保存规则" }));
    await vi.waitFor(() => {
      expect(screen.queryByRole("dialog")).toBeNull();
    });
    expect(savedPolicies.at(-1)?.customRules.map((r) => [r.id, r.reason])).toEqual([
      ["rule-1", "修改文档前必须二次确认"],
      ["rule-2", "允许 git status"],
    ]);

    // 快速连续切换两项工具权限：第 1 次请求挂起期间不并发重入，放行后自动补发最新合并快照。
    const countBeforeBurst = savedPolicies.length;
    holdNextCall = true;
    await user.click(
      within(screen.getByRole("radiogroup", { name: "写入文件" })).getByRole("radio", {
        name: "询问",
      }),
    );
    await user.click(
      within(screen.getByRole("radiogroup", { name: "编辑文件" })).getByRole("radio", {
        name: "拒绝",
      }),
    );
    expect(savedPolicies).toHaveLength(countBeforeBurst + 1);
    holdFirst.resolve?.();
    await vi.waitFor(() => {
      expect(savedPolicies).toHaveLength(countBeforeBurst + 2);
    });
    expect(savedPolicies.at(-1)?.builtinDefaults).toMatchObject({
      fileWrite: "ask",
      fileEdit: "deny",
    });
  });

  it("安全策略删除规则在途禁用编辑防错位、弹窗保存失败留窗报错可重试、连点部分失败回滚至最近持久化快照且不展示多余已保存小字", async () => {
    const user = userEvent.setup();
    let currentPolicy: SecurityPolicyDto = {
      ...basePolicy,
      customRules: [
        {
          id: "rule-0",
          effect: "deny",
          toolName: "file_write",
          workspaceBoundary: "outside_workspace",
          reason: "禁止越界写入",
        },
        {
          id: "rule-1",
          effect: "ask",
          riskLevel: "medium",
          toolName: "file_edit",
          workspaceBoundary: "inside_workspace",
          reason: "编辑前确认",
        },
      ],
    };

    const rerenderHolder: { current: (next: SecurityPolicyDto) => void } = {
      current: () => undefined,
    };
    const pendingGate: {
      mode: "resolve" | "reject-next" | "hold-reject" | "hold-resolve";
      release: (() => void) | null;
      rejectNext: boolean;
    } = { mode: "resolve", release: null, rejectNext: false };

    const savedPayloads: SaveSecurityPolicyInput[] = [];
    const onSaveSecurityPolicy = vi.fn(async (input: SaveSecurityPolicyInput) => {
      savedPayloads.push(input);
      if (pendingGate.mode === "hold-reject") {
        pendingGate.mode = "resolve";
        await new Promise<void>((resolve) => {
          pendingGate.release = resolve;
        });
        throw { code: "INTERNAL_ERROR", message: "删除规则写入失败", retryable: true };
      }
      if (pendingGate.mode === "hold-resolve") {
        pendingGate.mode = "resolve";
        await new Promise<void>((resolve) => {
          pendingGate.release = resolve;
        });
        currentPolicy = { ...currentPolicy, ...input };
        rerenderHolder.current(currentPolicy);
        return;
      }
      if (pendingGate.rejectNext) {
        pendingGate.rejectNext = false;
        throw { code: "INTERNAL_ERROR", message: "持久化落盘失败", retryable: true };
      }
      currentPolicy = { ...currentPolicy, ...input };
      rerenderHolder.current(currentPolicy);
    });

    const rendered = renderSettings({
      initialTab: "security",
      securityPolicy: currentPolicy,
      onSaveSecurityPolicy,
      aboutSlot: null,
    });
    rerenderHolder.current = (next) => {
      rendered.rerender(
        <SettingsView
          theme="system"
          onThemeChange={vi.fn()}
          isDesktop
          platform="windows"
          initialTab="security"
          runtimeStatus={baseStatus}
          securityPolicy={next}
          onSaveProfile={vi.fn().mockResolvedValue(baseStatus)}
          onDeleteProfile={vi.fn().mockResolvedValue(undefined)}
          onSyncModels={vi.fn().mockResolvedValue({ models: [] })}
          onSelectActiveModel={vi.fn().mockResolvedValue(undefined)}
          onSaveSecurityPolicy={onSaveSecurityPolicy}
          aboutSlot={null}
        />,
      );
    };

    // 1) 删除 rule-0 在途期间禁用所有规则的添加/编辑/删除按钮，杜绝回滚后索引错位覆盖；失败后完整回滚 [rule-0, rule-1]。
    pendingGate.mode = "hold-reject";
    await user.click(screen.getByRole("button", { name: "删除规则 rule-0" }));
    expect(screen.getByRole("button", { name: "添加规则" })).toBeDisabled();
    expect(screen.getByRole("button", { name: "编辑规则 rule-1" })).toBeDisabled();
    expect(screen.getByRole("button", { name: "删除规则 rule-1" })).toBeDisabled();

    pendingGate.release?.();
    await vi.waitFor(() => {
      expect(screen.getByRole("alert")).toHaveTextContent("删除规则写入失败");
    });
    expect(screen.getByText("rule-0")).toBeInTheDocument();
    expect(screen.getByText("rule-1")).toBeInTheDocument();
    expect(screen.getByRole("button", { name: "编辑规则 rule-1" })).toBeEnabled();

    // 2) 回滚后编辑 rule-1：首次提交失败保持弹窗打开并展示弹窗内 alert，重试成功后仅更新 rule-1 不覆盖 rule-0。
    await user.click(screen.getByRole("button", { name: "编辑规则 rule-1" }));
    const editDialog = screen.getByRole("dialog", { name: "编辑规则：rule-1" });
    const reasonInput = within(editDialog).getByLabelText("原因说明");
    await user.clear(reasonInput);
    await user.type(reasonInput, "更新后的确认理由");

    pendingGate.rejectNext = true;
    await user.click(within(editDialog).getByRole("button", { name: "保存规则" }));
    await vi.waitFor(() => {
      expect(within(editDialog).getByRole("alert")).toHaveTextContent("持久化落盘失败");
    });
    expect(screen.getByRole("dialog", { name: "编辑规则：rule-1" })).toBeInTheDocument();

    await user.click(within(editDialog).getByRole("button", { name: "保存规则" }));
    await vi.waitFor(() => {
      expect(screen.queryByRole("dialog")).toBeNull();
    });
    expect(currentPolicy.customRules.map((r) => [r.id, r.reason])).toEqual([
      ["rule-0", "禁止越界写入"],
      ["rule-1", "更新后的确认理由"],
    ]);

    // 3) 连续连点两项工具权限：第 1 次成功、第 2 次失败 -> 回滚至第 1 次已持久化快照（fileWrite=ask, fileEdit=allow）。
    pendingGate.mode = "hold-resolve";
    pendingGate.rejectNext = true;
    await user.click(
      within(screen.getByRole("radiogroup", { name: "写入文件" })).getByRole("radio", {
        name: "询问",
      }),
    );
    await user.click(
      within(screen.getByRole("radiogroup", { name: "编辑文件" })).getByRole("radio", {
        name: "拒绝",
      }),
    );
    pendingGate.release?.();
    await vi.waitFor(() => {
      expect(screen.getByRole("alert")).toHaveTextContent("持久化落盘失败");
    });
    expect(
      within(screen.getByRole("radiogroup", { name: "写入文件" })).getByRole("radio", {
        name: "询问",
      }),
    ).toHaveAttribute("aria-checked", "true");
    expect(
      within(screen.getByRole("radiogroup", { name: "编辑文件" })).getByRole("radio", {
        name: "允许",
      }),
    ).toHaveAttribute("aria-checked", "true");

    // 4) 禁用路径新增失败回滚；切入搜索仅命中“禁止访问的路径”时新增成功即时落盘且不展示多余“已保存”小字。
    pendingGate.rejectNext = true;
    const pathInput = screen.getByLabelText("新增禁止访问路径");
    await user.type(pathInput, "**/*.bad");
    await user.click(screen.getByRole("button", { name: "添加" }));
    await vi.waitFor(() => {
      expect(screen.getByRole("alert")).toHaveTextContent("持久化落盘失败");
    });
    expect(screen.getByRole("list", { name: "禁止访问路径列表" })).not.toHaveTextContent(
      "**/*.bad",
    );

    await user.type(screen.getByRole("searchbox", { name: "搜索设置" }), "禁止访问的路径");
    expect(screen.queryByRole("radiogroup", { name: "读取文件" })).toBeNull();
    await user.type(screen.getByLabelText("新增禁止访问路径"), "**/*.ok");
    await user.click(screen.getByRole("button", { name: "添加" }));
    await vi.waitFor(() => {
      expect(savedPayloads.at(-1)?.deniedPathPatterns).toContain("**/*.ok");
    });
    expect(screen.getByRole("list", { name: "禁止访问路径列表" })).toHaveTextContent("**/*.ok");
    expect(screen.queryByRole("alert")).toBeNull();
    expect(screen.queryByText("已保存")).toBeNull();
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

    // 1. 保存服务商进行中：按钮切为“保存中...”，关闭按钮禁用，Escape 与点击遮罩均不关闭。
    await user.click(screen.getByRole("button", { name: "编辑 Anthropic 官方" }));
    const editDialog = screen.getByRole("dialog", { name: "编辑服务商：Anthropic 官方" });
    await user.click(within(editDialog).getByRole("button", { name: "保存配置" }));

    expect(within(editDialog).getByRole("button", { name: "保存中..." })).toBeDisabled();
    expect(within(editDialog).getByRole("button", { name: "关闭对话框" })).toBeDisabled();
    await user.keyboard("{Escape}");
    await user.click(editDialog.parentElement as HTMLElement);
    expect(screen.getByRole("dialog", { name: "编辑服务商：Anthropic 官方" })).toBeInTheDocument();

    resolveSave(baseStatus);
    await vi.waitFor(() => {
      expect(screen.queryByRole("dialog")).toBeNull();
    });

    // 2. 删除服务商进行中：按钮切为“删除中...”，关闭按钮禁用，Escape 与点击遮罩均不关闭。
    await user.click(screen.getByRole("button", { name: "删除 Anthropic 公司中转" }));
    const deleteDialog = screen.getByRole("dialog", { name: "删除服务商" });
    await user.click(within(deleteDialog).getByRole("button", { name: "确认删除" }));

    expect(within(deleteDialog).getByRole("button", { name: "删除中..." })).toBeDisabled();
    expect(within(deleteDialog).getByRole("button", { name: "关闭对话框" })).toBeDisabled();
    await user.keyboard("{Escape}");
    await user.click(deleteDialog.parentElement as HTMLElement);
    expect(screen.getByRole("dialog", { name: "删除服务商" })).toBeInTheDocument();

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

    expect(screen.getByText("正在读取服务商配置")).toBeVisible();
    expect(screen.getByRole("button", { name: "添加服务商" })).toBeDisabled();

    await user.click(screen.getByRole("tab", { name: "安全与权限" }));
    expect(screen.getByText("正在读取权限配置")).toBeVisible();
    expect(screen.getByRole("button", { name: "添加规则" })).toBeDisabled();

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
    expect(screen.getByRole("button", { name: "添加规则" })).toBeDisabled();

    await user.click(screen.getByRole("tab", { name: "模型广场" }));
    expect(screen.getByRole("alert")).toHaveTextContent(
      "无法读取服务商配置：connection.json 权限不足",
    );
    expect(screen.getByRole("button", { name: "添加服务商" })).toBeDisabled();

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
    const providersPanel = screen.getByRole("tabpanel", { name: "模型广场" });
    expect(within(providersPanel).getByText("桌面应用中可用")).toBeVisible();
    expect(screen.getByRole("button", { name: "添加服务商" })).toBeDisabled();

    await user.click(screen.getByRole("tab", { name: "安全与权限" }));
    expect(screen.queryByRole("alert")).toBeNull();
    const securityPanel = screen.getByRole("tabpanel", { name: "安全与权限" });
    expect(within(securityPanel).getByText("桌面应用中可用")).toBeVisible();
    expect(screen.getByRole("button", { name: "添加规则" })).toBeDisabled();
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

  it("通用 Tab 单轮步数上限支持不限开关收放、整数校验、持久化保存与搜索命中", async () => {
    const user = userEvent.setup();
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
    for (const invalid of ["0", "1001", "12.5", "abc"]) {
      await user.clear(stepsInput);
      await user.type(stepsInput, invalid);
      await user.click(saveButton);
      expect(screen.getByRole("alert")).toHaveTextContent("步数上限须为 1 到 1000 之间的整数");
      expect(onSetMaxSteps).not.toHaveBeenCalled();
    }

    // 合法整数保存调用 set_max_steps(25)。
    await user.clear(stepsInput);
    await user.type(stepsInput, "25");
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
    await user.type(searchInput, "步数");
    expect(screen.getByRole("switch", { name: "不限" })).toBeVisible();
    expect(screen.queryByRole("radiogroup", { name: "主题外观" })).not.toBeInTheDocument();

    // 在搜索“外观”隐藏执行分组再清空搜索后，未保存的开关与输入草稿须完整保留。
    await user.clear(searchInput);
    await user.click(unlimitedSwitch);
    const draftStepsInput = screen.getByLabelText("单轮步数上限");
    await user.clear(draftStepsInput);
    await user.type(draftStepsInput, "45");
    await user.type(searchInput, "外观");
    expect(screen.getByRole("radiogroup", { name: "主题外观" })).toBeVisible();
    expect(screen.queryByRole("switch", { name: "不限" })).not.toBeInTheDocument();
    await user.clear(searchInput);
    expect(screen.getByRole("switch", { name: "不限" })).toHaveAttribute("aria-checked", "false");
    expect(screen.getByLabelText("单轮步数上限")).toHaveValue("45");
  });

  it("通用 Tab 单轮步数上限支持非空初值回显、外部状态刷新同步与 onSetMaxSteps 失败回滚", async () => {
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
    await user.type(currentInput, "60");
    await user.click(screen.getByRole("button", { name: "保存" }));
    expect(onSetMaxSteps).toHaveBeenLastCalledWith(60);
    expect(await screen.findByRole("alert")).toHaveTextContent("步数保存失败");
    expect(screen.queryByText(/已保存为/)).toBeNull();
    void saveButton;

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
    expect(screen.getByLabelText("单轮步数上限")).toHaveValue("120");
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
    let dialog = screen.getByRole("dialog", { name: "编辑服务商：Anthropic 公司中转" });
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
    dialog = screen.getByRole("dialog", { name: "编辑服务商：Anthropic 官方" });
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
    let dialog = screen.getByRole("dialog", { name: "编辑服务商：Anthropic 官方" });
    await user.click(within(dialog).getByRole("button", { name: /^claude-custom-preview/ }));
    await user.click(within(dialog).getByRole("button", { name: "保存配置" }));
    expect(submittedProfiles).toHaveLength(1);
    expect(submittedProfiles[0]?.preferredModel).toBe("claude-custom-preview");
    expect(screen.queryByRole("dialog")).toBeNull();

    // 2. 弹窗内同步模型拒绝与清除密钥拒绝均在弹窗底栏展示 role=alert 且不关闭弹窗。
    await user.click(screen.getByRole("button", { name: "编辑 Anthropic 官方" }));
    dialog = screen.getByRole("dialog", { name: "编辑服务商：Anthropic 官方" });
    onSyncModels.mockRejectedValueOnce({
      code: "PROVIDER_ERROR",
      message: "上游 /v1/models 返回 502",
      retryable: true,
    });
    await user.click(within(dialog).getByRole("button", { name: "同步模型" }));
    expect(await within(dialog).findByRole("alert")).toHaveTextContent("上游 /v1/models 返回 502");
    expect(screen.getByRole("dialog", { name: "编辑服务商：Anthropic 官方" })).toBeInTheDocument();

    onSaveProfile.mockRejectedValueOnce({
      code: "CREDENTIAL_ERROR",
      message: "钥匙串拒绝清除密钥",
      retryable: false,
    });
    await user.click(within(dialog).getByRole("button", { name: "清除" }));
    expect(await within(dialog).findByRole("alert")).toHaveTextContent("钥匙串拒绝清除密钥");
    expect(screen.getByRole("dialog", { name: "编辑服务商：Anthropic 官方" })).toBeInTheDocument();
    await user.click(within(dialog).getByRole("button", { name: "取消" }));

    // 3. 卡片模型行快速切换激活模型失败时展示页面级 role=alert。
    onSelectActiveModel.mockRejectedValueOnce({
      code: "STORAGE_ERROR",
      message: "写入激活模型失败",
      retryable: false,
    });
    await user.click(screen.getByRole("button", { name: "展开 Anthropic 公司中转 模型列表" }));
    const relayCard = screen.getByRole("article", { name: "Anthropic 公司中转" });
    await user.click(within(relayCard).getByRole("button", { name: "claude-sonnet-4-5" }));
    expect(await screen.findByRole("alert")).toHaveTextContent("写入激活模型失败");

    // 4. 安全策略即时保存失败时展示内联 role=alert 并回滚乐观态，再次切换成功即保存。
    await user.click(screen.getByRole("tab", { name: "安全与权限" }));
    onSaveSecurityPolicy.mockRejectedValueOnce({
      code: "STORAGE_ERROR",
      message: "policy.json 写入失败",
      retryable: false,
    });
    const writeGroup = screen.getByRole("radiogroup", { name: "写入文件" });
    await user.click(within(writeGroup).getByRole("radio", { name: "询问" }));
    expect(await screen.findByRole("alert")).toHaveTextContent("policy.json 写入失败");
    expect(within(writeGroup).getByRole("radio", { name: "允许" })).toHaveAttribute(
      "aria-checked",
      "true",
    );

    await user.click(within(writeGroup).getByRole("radio", { name: "询问" }));
    await vi.waitFor(() => {
      expect(onSaveSecurityPolicy).toHaveBeenCalledTimes(2);
    });
    expect(onSaveSecurityPolicy).toHaveBeenLastCalledWith(
      expect.objectContaining({
        builtinDefaults: expect.objectContaining({ fileWrite: "ask" }),
      }),
    );
    expect(screen.queryByRole("alert")).toBeNull();
    expect(screen.queryByText("已保存")).toBeNull();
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
    await user.click(screen.getByRole("button", { name: "添加服务商" }));
    let dialog = screen.getByRole("dialog", { name: "添加服务商" });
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
      within(dialog).getByText("该服务商未提供模型列表接口，已预置常用模型，可手动补充"),
    ).toBeVisible();
    expect(within(dialog).getByRole("list", { name: "模型列表" })).toHaveTextContent("glm-5.4");
    await user.click(within(dialog).getByRole("button", { name: "取消" }));

    // 4. 编辑已存密钥自定义配置改主机未填新密钥 -> 内联提示并拦截提交，填入新密钥后放行。
    await user.click(screen.getByRole("button", { name: "编辑 OpenAI Chat 网关" }));
    dialog = screen.getByRole("dialog", { name: "编辑服务商：OpenAI Chat 网关" });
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
    dialog = screen.getByRole("dialog", { name: "编辑服务商：Anthropic 公司中转" });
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
    await user.click(screen.getByRole("button", { name: "添加服务商" }));
    let dialog = screen.getByRole("dialog", { name: "添加服务商" });
    await pickCustomSelectOption(user, "服务商", "DeepSeek");
    await user.type(within(dialog).getByLabelText("API 密钥"), "sk-deepseek-1");
    await user.click(within(dialog).getByRole("button", { name: "保存配置" }));

    expect(screen.queryByRole("dialog")).toBeNull();
    expect(screen.getByRole("status")).toHaveTextContent("配置已保存，正在同步模型…");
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
    expect(await screen.findByRole("status")).toHaveTextContent("配置已保存，已同步 2 个模型");

    // 2. 新建 DeepSeek 预设不填密钥 -> 不调用刷新，仅显示“配置已保存”。
    await user.click(screen.getByRole("button", { name: "添加服务商" }));
    dialog = screen.getByRole("dialog", { name: "添加服务商" });
    await pickCustomSelectOption(user, "服务商", "DeepSeek");
    await user.click(within(dialog).getByRole("button", { name: "保存配置" }));
    expect(onRefreshModels).toHaveBeenCalledTimes(1);
    expect(screen.getByRole("status")).toHaveTextContent("配置已保存");

    // 3. 新建智谱预设填密钥（supportsModelListing: false）-> 不调用刷新，仅显示“配置已保存”。
    await user.click(screen.getByRole("button", { name: "添加服务商" }));
    dialog = screen.getByRole("dialog", { name: "添加服务商" });
    await pickCustomSelectOption(user, "服务商", "智谱");
    await user.type(within(dialog).getByLabelText("API 密钥"), "sk-zhipu-1");
    await user.click(within(dialog).getByRole("button", { name: "保存配置" }));
    expect(onRefreshModels).toHaveBeenCalledTimes(1);
    expect(screen.getByRole("status")).toHaveTextContent("配置已保存");

    // 4. 编辑已有配置只改名 -> 不调用刷新。
    await user.click(screen.getByRole("button", { name: "编辑 Anthropic 官方" }));
    dialog = screen.getByRole("dialog", { name: "编辑服务商：Anthropic 官方" });
    const nameInput = within(dialog).getByLabelText("配置名称");
    await user.clear(nameInput);
    await user.type(nameInput, "Anthropic 改名");
    await user.click(within(dialog).getByRole("button", { name: "保存配置" }));
    expect(onRefreshModels).toHaveBeenCalledTimes(1);
    expect(screen.getByRole("status")).toHaveTextContent("配置已保存");

    // 5. 刷新失败 -> 展示 role=alert 且配置仍在列表中。
    onRefreshModels.mockResolvedValueOnce({
      status: "error",
      error: { code: "PROVIDER_ERROR", message: "HTTP 401 未授权", retryable: false },
    });
    await user.click(screen.getByRole("button", { name: "编辑 Anthropic 官方" }));
    dialog = screen.getByRole("dialog", { name: "编辑服务商：Anthropic 官方" });
    await user.type(within(dialog).getByLabelText("API 密钥"), "sk-ant-bad");
    await user.click(within(dialog).getByRole("button", { name: "保存配置" }));
    expect(onRefreshModels).toHaveBeenCalledTimes(2);
    expect(await screen.findByRole("alert")).toHaveTextContent(
      "配置已保存，但模型同步失败：HTTP 401 未授权。可稍后重试同步或手动添加模型",
    );
    expect(screen.getByText("Anthropic 官方")).toBeVisible();

    // 6. 过期刷新返回 { status: "stale" } 时不覆盖页面反馈。
    onRefreshModels.mockResolvedValueOnce({ status: "stale" });
    await user.click(screen.getByRole("button", { name: "编辑 Anthropic 官方" }));
    dialog = screen.getByRole("dialog", { name: "编辑服务商：Anthropic 官方" });
    await user.type(within(dialog).getByLabelText("API 密钥"), "sk-ant-stale-check");
    await user.click(within(dialog).getByRole("button", { name: "保存配置" }));
    expect(screen.queryByRole("alert")).toBeNull();
    expect(screen.getByRole("status")).toHaveTextContent("配置已保存，正在同步模型…");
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
    const dialog = screen.getByRole("dialog", { name: "编辑服务商：OpenAI Chat 网关" });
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

  it("高级折叠区内认证模式 Select 与流式用量统计 Switch 交互切换后正确写入保存载荷", async () => {
    const user = userEvent.setup();
    const submitted: SaveProviderProfileInput[] = [];
    const onSaveProfile = vi.fn(async (input: SaveProviderProfileInput) => {
      submitted.push(input);
      return buildSavedStatus(baseStatus, input);
    });

    renderSettings({ initialTab: "providers", onSaveProfile, aboutSlot: null });

    // 1. 自定义 Anthropic 展开高级并切换认证模式为 Bearer Token 后保存。
    await user.click(screen.getByRole("button", { name: "添加服务商" }));
    let dialog = screen.getByRole("dialog", { name: "添加服务商" });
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

    // 2. 自定义 OpenAI Chat 展开高级并将流式用量统计开关从默认开启切为关闭后保存。
    await user.click(screen.getByRole("button", { name: "添加服务商" }));
    dialog = screen.getByRole("dialog", { name: "添加服务商" });
    await pickCustomSelectOption(user, "服务商", "自定义");
    await user.type(within(dialog).getByLabelText("配置名称"), "自定义 Chat 关用量");
    await pickCustomSelectOption(user, "接口类型", "OpenAI Chat Completions");
    await user.type(within(dialog).getByLabelText("Base URL"), "https://chat-custom.example.com");
    await user.click(within(dialog).getByRole("button", { name: /高级选项/ }));
    const usageSwitch = within(dialog).getByRole("switch", { name: "流式用量统计" });
    expect(usageSwitch).toHaveAttribute("aria-checked", "true");
    await user.click(usageSwitch);
    expect(usageSwitch).toHaveAttribute("aria-checked", "false");
    await user.click(within(dialog).getByRole("button", { name: "保存配置" }));

    expect(submitted).toHaveLength(2);
    expect(submitted[1]?.custom).toEqual({
      protocol: "openai_chat_completions",
      baseUrl: "https://chat-custom.example.com",
      includeUsage: false,
    });
    expect(screen.queryByRole("dialog")).toBeNull();

    // 3. 编辑自定义 OpenAI Chat 将流式用量统计开关切关再切开保存：不传 includeUsage。
    await user.click(screen.getByRole("button", { name: "编辑 OpenAI Chat 网关" }));
    dialog = screen.getByRole("dialog", { name: "编辑服务商：OpenAI Chat 网关" });
    await user.click(within(dialog).getByRole("button", { name: /高级选项/ }));
    const editUsageSwitch = within(dialog).getByRole("switch", { name: "流式用量统计" });
    await user.click(editUsageSwitch);
    expect(editUsageSwitch).toHaveAttribute("aria-checked", "false");
    await user.click(editUsageSwitch);
    expect(editUsageSwitch).toHaveAttribute("aria-checked", "true");
    await user.click(within(dialog).getByRole("button", { name: "保存配置" }));

    expect(submitted).toHaveLength(3);
    expect(submitted[2]?.custom).toEqual({
      protocol: "openai_chat_completions",
      baseUrl: "https://chat-gw.example.com",
    });
    expect("includeUsage" in (submitted[2]?.custom ?? {})).toBe(false);
  });

  it("模型广场支持厂商图标、多模型搜索与正常视口滚动窗、卡片行内刷新以及空态/底部快速接入网格", async () => {
    const user = userEvent.setup();
    const manyModels = Array.from({ length: 18 }, (_, i) => `openrouter-model-${i + 1}`);
    const multiModelStatus: RuntimeStatusDto = {
      ...baseStatus,
      activeProfileId: "or-main",
      activeModel: "openrouter-model-2",
      profiles: [
        {
          id: "or-main",
          name: "OpenRouter 聚合",
          preset: "openrouter",
          protocol: "openai_chat_completions",
          baseUrl: "https://openrouter.ai/api",
          maxOutputTokens: null,
          syncedModels: manyModels,
          customModels: ["my-custom-lora"],
          reasoningEfforts: {},
          supportedReasoningEfforts: OPENAI_EFFORTS,
          supportsModelListing: true,
          apiKeyConfigured: true,
        },
        ...(baseStatus.profiles[2] ? [baseStatus.profiles[2]] : []),
      ],
    };

    const onRefreshModels = vi.fn(
      async (profileId: string): Promise<RefreshProviderModelsOutcome> => ({
        status: "updated",
        runtimeStatus: {
          ...multiModelStatus,
          profiles: multiModelStatus.profiles.map((p) =>
            p.id === profileId ? { ...p, syncedModels: ["refreshed-model-1"] } : p,
          ),
        },
      }),
    );

    const { unmount } = renderSettings({
      initialTab: "providers",
      runtimeStatus: multiModelStatus,
      onRefreshModels,
      aboutSlot: null,
    });

    // 1. 激活服务商默认展开、展示厂商图标与 260px 独立滚动视口，内置预设不暴露官方域名而自定义网关展示主机名。
    const orCard = screen.getByRole("article", { name: "OpenRouter 聚合" });
    expect(orCard.querySelector('svg[data-provider-icon="openrouter"]')).not.toBeNull();
    expect(orCard).not.toHaveTextContent("openrouter.ai");
    const customChatCard = screen.getByRole("article", { name: "OpenAI Chat 网关" });
    expect(customChatCard).toHaveTextContent("chat-gw.example.com");
    const modelList = within(orCard).getByRole("list", { name: "OpenRouter 聚合 模型列表" });
    expect(modelList).toHaveClass("max-h-[260px]", "overflow-y-auto");
    expect(within(orCard).getByText("19 个模型")).toBeVisible();

    const modelSearch = within(orCard).getByRole("searchbox", { name: "搜索 OpenRouter 聚合 模型" });
    await user.type(modelSearch, "model-18");
    expect(within(orCard).getByText("1 / 19")).toBeVisible();
    expect(within(modelList).getByText("openrouter-model-18")).toBeVisible();
    expect(within(modelList).queryByText("openrouter-model-1")).toBeNull();

    await user.clear(modelSearch);
    await user.type(modelSearch, "no-such-model");
    expect(within(orCard).getByText("未找到匹配“no-such-model”的模型")).toBeVisible();
    await user.click(within(orCard).getByRole("button", { name: "清空筛选" }));
    expect(modelSearch).toHaveValue("");
    expect(within(orCard).getByText("19 个模型")).toBeVisible();

    // 2. 卡片头部行内刷新触发 onRefreshModels 并反馈同步条数；拒绝时展示页面级 alert。
    await user.click(within(orCard).getByRole("button", { name: "刷新 OpenRouter 聚合 模型列表" }));
    expect(onRefreshModels).toHaveBeenCalledWith("or-main");
    expect(await screen.findByRole("status")).toHaveTextContent("「OpenRouter 聚合」已同步 1 个模型");

    onRefreshModels.mockResolvedValueOnce({
      status: "error",
      error: { code: "PROVIDER_ERROR", message: "拉取超时", retryable: true },
    });
    await user.click(within(orCard).getByRole("button", { name: "刷新 OpenRouter 聚合 模型列表" }));
    expect(await screen.findByRole("alert")).toHaveTextContent("拉取超时");

    // 3. 底部“快速添加”列出尚未接入的厂商预设，点击“DeepSeek”直接预选打开添加弹窗。
    const deepseekQuickBtn = screen.getByRole("button", { name: "DeepSeek" });
    expect(deepseekQuickBtn.querySelector('svg[data-provider-icon="deepseek"]')).not.toBeNull();
    await user.click(deepseekQuickBtn);
    const dsDialog = screen.getByRole("dialog", { name: "添加服务商" });
    expect(within(dsDialog).getByRole("combobox", { name: "服务商" })).toHaveTextContent("DeepSeek");
    expect(within(dsDialog).getByLabelText("配置名称")).toHaveValue("DeepSeek");
    await user.click(within(dsDialog).getByRole("button", { name: "取消" }));
    unmount();

    // 4. 空态（0 个已配置服务商）直接展示全部厂商快速接入网格，点击智谱即打开预选智谱弹窗。
    renderSettings({
      initialTab: "providers",
      runtimeStatus: {
        ...baseStatus,
        activeProfileId: null,
        activeModel: null,
        profiles: [],
      },
      aboutSlot: null,
    });
    const zhipuTile = screen.getByRole("button", { name: "智谱" });
    expect(zhipuTile.querySelector('svg[data-provider-icon="zhipu"]')).not.toBeNull();
    await user.click(zhipuTile);
    const zpDialog = screen.getByRole("dialog", { name: "添加服务商" });
    expect(within(zpDialog).getByRole("combobox", { name: "服务商" })).toHaveTextContent("智谱");
    expect(within(zpDialog).getByRole("list", { name: "模型列表" })).toHaveTextContent("glm-5.4");
    await user.click(within(zpDialog).getByRole("button", { name: "取消" }));
  });

  it("卡片零模型空态区分“同步模型”与“去配置”分支，自定义主机摘要与内置预设隔离展示", async () => {
    const user = userEvent.setup();
    const emptyModelsStatus: RuntimeStatusDto = {
      ...baseStatus,
      activeProfileId: "ds-empty-ready",
      activeModel: null,
      profiles: [
        {
          id: "ds-empty-ready",
          name: "DeepSeek 空模型有密钥",
          preset: "deepseek",
          protocol: "openai_chat_completions",
          baseUrl: "https://api.deepseek.com",
          maxOutputTokens: null,
          syncedModels: [],
          customModels: [],
          reasoningEfforts: {},
          supportedReasoningEfforts: OPENAI_EFFORTS,
          supportsModelListing: true,
          apiKeyConfigured: true,
        },
        {
          id: "custom-empty-nokey",
          name: "自建网关空模型无密钥",
          preset: "custom",
          protocol: "openai_chat_completions",
          baseUrl: "https://empty-gw.example.com:8443/v1",
          custom: {
            protocol: "openai_chat_completions",
            baseUrl: "https://empty-gw.example.com:8443/v1",
          },
          maxOutputTokens: null,
          syncedModels: [],
          customModels: [],
          reasoningEfforts: {},
          supportedReasoningEfforts: OPENAI_EFFORTS,
          supportsModelListing: true,
          apiKeyConfigured: false,
        },
      ],
    };

    const onRefreshModels = vi.fn(
      async (): Promise<RefreshProviderModelsOutcome> => ({
        status: "updated",
        runtimeStatus: emptyModelsStatus,
      }),
    );

    renderSettings({
      initialTab: "providers",
      runtimeStatus: emptyModelsStatus,
      onRefreshModels,
      aboutSlot: null,
    });

    // 已配密钥且支持列模型的零模型卡片默认展开并显示“同步模型”，点击调用 onRefreshModels。
    const readyEmptyCard = screen.getByRole("article", { name: "DeepSeek 空模型有密钥" });
    expect(readyEmptyCard).not.toHaveTextContent("api.deepseek.com");
    expect(within(readyEmptyCard).getByText("暂无可用模型")).toBeVisible();
    await user.click(within(readyEmptyCard).getByRole("button", { name: "同步模型" }));
    expect(onRefreshModels).toHaveBeenCalledWith("ds-empty-ready");

    // 缺密钥零模型自定义卡片显示主机与“未配密钥”，展开后展示“去配置”并打开编辑弹窗。
    const nokeyCard = screen.getByRole("article", { name: "自建网关空模型无密钥" });
    expect(nokeyCard).toHaveTextContent("empty-gw.example.com:8443");
    expect(within(nokeyCard).getByText("未配密钥")).toBeVisible();
    await user.click(within(nokeyCard).getByRole("button", { name: "展开 自建网关空模型无密钥 模型列表" }));
    expect(within(nokeyCard).getByText("暂无可用模型")).toBeVisible();
    await user.click(within(nokeyCard).getByRole("button", { name: "去配置" }));
    expect(screen.getByRole("dialog", { name: "编辑服务商：自建网关空模型无密钥" })).toBeVisible();
  });

  it("模型实际连通测试：卡片并发/清除密钥取消/刷新/删除失效防乱序，弹窗失败告警与 A->B->A 及全连接参数变更失效", async () => {
    const user = userEvent.setup();
    const pendingProbes: Array<{
      input: { profileId?: string | null; preset: string; model: string; apiKey?: string | null };
      resolve: (res: { model: string; latencyMs: number }) => void;
      reject: (err: unknown) => void;
    }> = [];
    const onTestModel = vi.fn(
      (input: { profileId?: string | null; preset: string; model: string; apiKey?: string | null }) =>
        new Promise<{ model: string; latencyMs: number }>((resolve, reject) => {
          pendingProbes.push({ input, resolve, reject });
        }),
    );

    renderSettings({
      initialTab: "providers",
      onTestModel,
      aboutSlot: null,
    });

    // 1. 卡片内并发测试两个模型：一个成功显示“已连通 · 184ms”，一个失败显示“连接失败”与行下告警。
    const antCard = screen.getByRole("article", { name: "Anthropic 官方" });
    await user.click(within(antCard).getByRole("button", { name: "测试模型 claude-sonnet-4-5 连通性" }));
    await user.click(within(antCard).getByRole("button", { name: "测试模型 claude-custom-preview 连通性" }));
    expect(pendingProbes).toHaveLength(2);
    expect(within(antCard).getAllByText("测试中")).toHaveLength(2);

    pendingProbes[0]?.resolve({ model: "claude-sonnet-4-5", latencyMs: 184 });
    expect(await within(antCard).findByText("已连通 · 184ms")).toBeVisible();

    pendingProbes[1]?.reject({
      code: "PROVIDER_ERROR",
      message: "模型 claude-custom-preview 不存在（404）",
      retryable: false,
    });
    expect(await within(antCard).findByText("连接失败")).toBeVisible();
    expect(within(antCard).getByRole("alert")).toHaveTextContent("模型 claude-custom-preview 不存在（404）");

    // 2. 卡片探测在途期间进入编辑弹窗点击“清除”密钥后直接点“取消”关闭 -> 卡片旧结果清空且迟到在途响应被丢弃。
    await user.click(
      within(antCard).getByRole("button", { name: /重新测试模型 claude-sonnet-4-5 连通性/ }),
    );
    expect(pendingProbes).toHaveLength(3);
    await user.click(within(antCard).getByRole("button", { name: "编辑 Anthropic 官方" }));
    let editDialog = screen.getByRole("dialog", { name: "编辑服务商：Anthropic 官方" });
    await user.click(within(editDialog).getByRole("button", { name: "清除" }));
    await user.click(within(editDialog).getByRole("button", { name: "取消" }));
    expect(screen.queryByRole("dialog")).toBeNull();
    expect(within(antCard).queryByText("已连通 · 184ms")).toBeNull();
    expect(within(antCard).queryByText("连接失败")).toBeNull();
    expect(within(antCard).queryByText("测试中")).toBeNull();

    await act(async () => {
      pendingProbes[2]?.resolve({ model: "claude-sonnet-4-5", latencyMs: 888 });
      await Promise.resolve();
    });
    expect(within(antCard).queryByText("已连通 · 888ms")).toBeNull();
    expect(
      within(antCard).getByRole("button", { name: "测试模型 claude-sonnet-4-5 连通性" }),
    ).toBeVisible();

    // 3. 再次触发探测挂起期间编辑并保存该服务商 -> 冲刷微任务后迟到探测响应不得回写。
    await user.click(within(antCard).getByRole("button", { name: "测试模型 claude-sonnet-4-5 连通性" }));
    expect(pendingProbes).toHaveLength(4);
    await user.click(within(antCard).getByRole("button", { name: "编辑 Anthropic 官方" }));
    editDialog = screen.getByRole("dialog", { name: "编辑服务商：Anthropic 官方" });
    await user.click(within(editDialog).getByRole("button", { name: "保存配置" }));
    expect(screen.queryByRole("dialog")).toBeNull();

    await act(async () => {
      pendingProbes[3]?.resolve({ model: "claude-sonnet-4-5", latencyMs: 999 });
      await Promise.resolve();
    });
    expect(within(antCard).queryByText("已连通 · 999ms")).toBeNull();
    expect(
      within(antCard).getByRole("button", { name: "测试模型 claude-sonnet-4-5 连通性" }),
    ).toBeVisible();

    // 4. 弹窗保存前模型连通测试：覆盖成功、失败告警、A->B->A 改密钥不复活且丢弃迟到响应。
    await user.click(screen.getByRole("button", { name: "添加服务商" }));
    const newDialog = screen.getByRole("dialog", { name: "添加服务商" });
    await pickCustomSelectOption(user, "服务商", "智谱");
    const keyInput = within(newDialog).getByLabelText("API 密钥");
    await user.type(keyInput, "sk-zhipu-draft-1");
    await user.click(within(newDialog).getByRole("button", { name: "测试模型 glm-5.4 连通性" }));
    expect(pendingProbes).toHaveLength(5);
    expect(pendingProbes[4]?.input).toEqual({
      preset: "zhipu",
      apiKey: "sk-zhipu-draft-1",
      model: "glm-5.4",
    });

    // 先测失败分支：弹窗模型行下展示 role=alert 与“连接失败”。
    pendingProbes[4]?.reject({
      code: "PROVIDER_ERROR",
      message: "智谱 API Key 无效（401）",
      retryable: false,
    });
    expect(await within(newDialog).findByText("连接失败")).toBeVisible();
    expect(within(newDialog).getByRole("alert")).toHaveTextContent("智谱 API Key 无效（401）");

    // 重试成功显示“已连通 · 215ms”，随后执行 A->B->A 改密钥（加 '2' 再退格删回原串）：旧成功态不得复活。
    await user.click(within(newDialog).getByRole("button", { name: "重试测试模型 glm-5.4 连通性" }));
    expect(pendingProbes).toHaveLength(6);
    pendingProbes[5]?.resolve({ model: "glm-5.4", latencyMs: 215 });
    expect(await within(newDialog).findByText("已连通 · 215ms")).toBeVisible();

    await user.type(keyInput, "2");
    expect(within(newDialog).queryByText("已连通 · 215ms")).toBeNull();
    await user.type(keyInput, "{Backspace}");
    expect(keyInput).toHaveValue("sk-zhipu-draft-1");
    expect(within(newDialog).queryByText("已连通 · 215ms")).toBeNull();

    // 在途请求期间执行 A->B->A 改回原密钥：冲刷微任务与 React 提交后，迟到响应必须被单调纪元丢弃。
    await user.click(within(newDialog).getByRole("button", { name: "测试模型 glm-5.4 连通性" }));
    expect(pendingProbes).toHaveLength(7);
    await user.type(keyInput, "x{Backspace}");
    expect(within(newDialog).queryByText("测试中")).toBeNull();
    await act(async () => {
      pendingProbes[6]?.resolve({ model: "glm-5.4", latencyMs: 777 });
      await Promise.resolve();
    });
    expect(within(newDialog).getByText("glm-5.4")).toBeVisible();
    expect(within(newDialog).queryByText("已连通 · 777ms")).toBeNull();
    expect(
      within(newDialog).getByRole("button", { name: "测试模型 glm-5.4 连通性" }),
    ).toBeVisible();

    // 5. 切自定义服务商验证 authMode / baseUrl / protocol / preset 变更均清空弹窗探测结果。
    await pickCustomSelectOption(user, "服务商", "自定义");
    await user.type(within(newDialog).getByLabelText("Base URL"), "https://probe-gw.example.com");
    await user.type(within(newDialog).getByLabelText("手动添加模型"), "custom-probe-model");
    await user.click(within(newDialog).getByRole("button", { name: "添加" }));

    // 5a. 改 authMode 清空探测态。
    await user.click(within(newDialog).getByRole("button", { name: "测试模型 custom-probe-model 连通性" }));
    pendingProbes.at(-1)?.resolve({ model: "custom-probe-model", latencyMs: 111 });
    expect(await within(newDialog).findByText("已连通 · 111ms")).toBeVisible();
    await user.click(within(newDialog).getByRole("button", { name: /高级选项/ }));
    await pickCustomSelectOption(user, "认证模式", "Bearer Token");
    expect(within(newDialog).queryByText("已连通 · 111ms")).toBeNull();

    // 5b. 改 baseUrl 清空探测态。
    await user.click(within(newDialog).getByRole("button", { name: "测试模型 custom-probe-model 连通性" }));
    pendingProbes.at(-1)?.resolve({ model: "custom-probe-model", latencyMs: 112 });
    expect(await within(newDialog).findByText("已连通 · 112ms")).toBeVisible();
    await user.type(within(newDialog).getByLabelText("Base URL"), "/v2");
    expect(within(newDialog).queryByText("已连通 · 112ms")).toBeNull();

    // 5c. 改 protocol 清空探测态。
    await user.click(within(newDialog).getByRole("button", { name: "测试模型 custom-probe-model 连通性" }));
    pendingProbes.at(-1)?.resolve({ model: "custom-probe-model", latencyMs: 113 });
    expect(await within(newDialog).findByText("已连通 · 113ms")).toBeVisible();
    await pickCustomSelectOption(user, "接口类型", "OpenAI Responses");
    expect(within(newDialog).queryByText("已连通 · 113ms")).toBeNull();

    // 5d. 改 preset 后重新补充同名模型并冲刷微任务：原预设在途迟到响应不得污染当前模型行。
    await user.click(within(newDialog).getByRole("button", { name: "测试模型 custom-probe-model 连通性" }));
    const presetSwitchProbe = pendingProbes.at(-1);
    await pickCustomSelectOption(user, "服务商", "智谱");
    await user.type(within(newDialog).getByLabelText("手动添加模型"), "custom-probe-model");
    await user.click(within(newDialog).getByRole("button", { name: "添加" }));
    await act(async () => {
      presetSwitchProbe?.resolve({ model: "custom-probe-model", latencyMs: 114 });
      await Promise.resolve();
    });
    expect(within(newDialog).getByText("custom-probe-model")).toBeVisible();
    expect(within(newDialog).queryByText("已连通 · 114ms")).toBeNull();
    expect(
      within(newDialog).getByRole("button", { name: "测试模型 custom-probe-model 连通性" }),
    ).toBeVisible();
  });
});
