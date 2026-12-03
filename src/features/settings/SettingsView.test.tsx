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

function renderSettings(
  overrides?: Partial<React.ComponentProps<typeof SettingsView>>,
) {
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

  const result = render(
    <SettingsView
      theme={overrides?.theme ?? "system"}
      onThemeChange={onThemeChange}
      isDesktop={overrides?.isDesktop ?? true}
      runtimeStatus={overrides && "runtimeStatus" in overrides ? (overrides.runtimeStatus ?? null) : baseStatus}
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
  };
}

describe("SettingsView 多协议连接配置与持久化安全策略", () => {
  it("支持切换外观偏好、展示同协议多配置列表并经 slot 渲染关于诊断内容", async () => {
    const { onThemeChange, onSelectActiveModel } = renderSettings();

    const select = screen.getByRole("combobox", { name: "主题外观" });
    await userEvent.selectOptions(select, "dark");
    expect(onThemeChange).toHaveBeenCalledWith("dark");
    expect(screen.getByText("版本槽位内容")).toBeInTheDocument();

    // 同协议两个配置与 OpenAI Chat 配置全部展示在同一分组列表中。
    expect(screen.getByText("Anthropic 官方")).toBeInTheDocument();
    expect(screen.getByText("Anthropic 公司中转")).toBeInTheDocument();
    expect(screen.getByText("OpenAI Chat 网关")).toBeInTheDocument();

    // 非当前激活配置可直接点击“启用”切换模型。
    const activateButtons = screen.getAllByRole("button", { name: "启用" });
    expect(activateButtons.length).toBeGreaterThanOrEqual(2);
    await userEvent.click(activateButtons[0] as HTMLElement);
    expect(onSelectActiveModel).toHaveBeenCalledWith("ant-relay", "claude-sonnet-4-5");
  });

  it("编辑配置：留空 API 密钥不传 apiKey、传新密钥保存后清空密码框、报错保留钥匙串状态、清除密钥仅传 clearApiKey 并支持删除", async () => {
    const submitted: SaveProviderProfileInput[] = [];
    const onSaveProfile = vi.fn(async (input: SaveProviderProfileInput) => {
      submitted.push(input);
    });
    const onDeleteProfile = vi.fn().mockResolvedValue(undefined);

    renderSettings({ onSaveProfile, onDeleteProfile, aboutSlot: null });

    // 打开首个配置（Anthropic 官方）的编辑表单。
    const editButtons = screen.getAllByRole("button", { name: "编辑" });
    await userEvent.click(editButtons[0] as HTMLElement);

    await userEvent.click(screen.getByRole("button", { name: "保存配置" }));
    expect(submitted).toHaveLength(1);
    expect("apiKey" in (submitted[0] ?? {})).toBe(false);
    expect(submitted[0]?.id).toBe("ant-main");

    const keyInput = screen.getByLabelText("API 密钥") as HTMLInputElement;
    await userEvent.type(keyInput, "sk-ant-new-secret-999");
    await userEvent.click(screen.getByRole("button", { name: "保存配置" }));

    expect(submitted[1]?.apiKey).toBe("sk-ant-new-secret-999");
    expect(keyInput.value).toBe("");
    expect(screen.getByRole("status")).toHaveTextContent("连接配置已保存");

    // 点击“清除密钥”仅传 clearApiKey 而不传 apiKey。
    await userEvent.click(screen.getByRole("button", { name: "清除密钥" }));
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
    await userEvent.clear(urlInput);
    await userEvent.type(urlInput, "file:///etc/passwd");
    await userEvent.click(screen.getByRole("button", { name: "保存配置" }));

    const alert = await screen.findByRole("alert");
    expect(alert).toHaveTextContent("baseUrl 仅允许 http:// 或 https:// 协议");
    expect(alert).toHaveClass("bg-danger-soft", "text-danger", "text-ui", "rounded-sm");
    expect(screen.getByText("已存入系统钥匙串")).toBeInTheDocument();

    // 删除第二个配置触发 onDeleteProfile。
    await userEvent.click(screen.getByRole("button", { name: "删除连接配置 Anthropic 公司中转" }));
    expect(onDeleteProfile).toHaveBeenCalledWith("ant-relay");
  });

  it("支持新增三协议配置、同步 /v1/models 保留自定义模型、手动增删与关键字筛选", async () => {
    const syncedInputs: SyncProviderModelsInput[] = [];
    const savedInputs: SaveProviderProfileInput[] = [];
    const onSyncModels = vi.fn(async (input: SyncProviderModelsInput) => {
      syncedInputs.push(input);
      return { models: ["gpt-5", "gpt-5-mini"] };
    });
    const onSaveProfile = vi.fn(async (input: SaveProviderProfileInput) => {
      savedInputs.push(input);
    });

    renderSettings({ onSyncModels, onSaveProfile, aboutSlot: null });

    await userEvent.click(screen.getByRole("button", { name: "新增配置" }));
    await userEvent.type(screen.getByLabelText("配置名称"), "OpenAI Chat 备用");
    await userEvent.selectOptions(screen.getByLabelText("协议类型"), "openai_chat_completions");

    // 切到 OpenAI Chat 后出现协议专属选项。
    expect(screen.getByLabelText("系统提示词角色")).toBeInTheDocument();
    expect(screen.getByLabelText("输出上限字段")).toBeInTheDocument();
    expect(screen.getByLabelText("流式用量统计")).toBeInTheDocument();

    // 切到 OpenAI Responses 后展示无状态提示。
    await userEvent.selectOptions(screen.getByLabelText("协议类型"), "openai_responses");
    expect(screen.getByText("无状态")).toBeInTheDocument();

    // 先手动添加一个自定义模型，再执行 /v1/models 同步，确认自定义模型不被覆盖。
    await userEvent.type(screen.getByLabelText("手动添加模型"), "my-custom-o4");
    await userEvent.click(screen.getAllByRole("button", { name: "添加" })[0] as HTMLElement);
    await userEvent.type(screen.getByLabelText("API 密钥"), "sk-openai-temp-key");
    await userEvent.click(screen.getByRole("button", { name: "同步模型" }));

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
    await userEvent.type(filterInput, "custom{enter}");
    expect(savedInputs).toHaveLength(0);
    expect(within(modelList).queryByText("gpt-5")).toBeNull();
    expect(within(modelList).getByText("my-custom-o4")).toBeInTheDocument();
    await userEvent.clear(filterInput);

    // 移除一个同步模型后保存，校验 syncedModels 与 customModels 分离提交。
    await userEvent.click(screen.getByRole("button", { name: "移除模型 gpt-5-mini" }));
    await userEvent.click(screen.getByRole("button", { name: "保存配置" }));
    expect(savedInputs).toHaveLength(1);
    expect(savedInputs[0]).toMatchObject({
      name: "OpenAI Chat 备用",
      protocol: "openai_responses",
      syncedModels: ["gpt-5"],
      customModels: ["my-custom-o4"],
    });
  });

  it("安全策略分组支持五工具默认权限、只读高危基线、自定义规则约束与禁用路径增删重置", async () => {
    const savedPolicies: SaveSecurityPolicyInput[] = [];
    const onSaveSecurityPolicy = vi.fn(async (input: SaveSecurityPolicyInput) => {
      savedPolicies.push(input);
    });

    renderSettings({ onSaveSecurityPolicy, aboutSlot: null });

    // 高危命令拒绝基线固定只读“强制开启”。
    expect(screen.getByText("高危命令拒绝基线")).toBeInTheDocument();
    expect(screen.getByText("强制开启")).toBeInTheDocument();

    // 修改内置工具默认权限。
    await userEvent.selectOptions(screen.getByLabelText("写入文件（file_write）"), "allow");
    await userEvent.selectOptions(screen.getByLabelText("编辑文件（file_edit）"), "deny");

    // 新增自定义规则：先测 allow 约束（无“全部工具”与“仅工作区外”），再建 terminal_exec 规则。
    await userEvent.click(screen.getByRole("button", { name: "新增规则" }));
    await userEvent.selectOptions(screen.getByLabelText("策略动作"), "allow");
    const toolSelect = screen.getByLabelText("目标工具");
    expect(within(toolSelect).queryByRole("option", { name: "全部工具" })).toBeNull();
    const boundarySelect = screen.getByLabelText("工作区边界");
    expect(within(boundarySelect).queryByRole("option", { name: "仅工作区外" })).toBeNull();

    await userEvent.selectOptions(toolSelect, "terminal_exec");
    expect(screen.getByLabelText("命令模式（可选）")).toBeInTheDocument();
    await userEvent.type(screen.getByLabelText("命令模式（可选）"), "cargo test*");
    // 在规则说明输入框按 Enter 应触发规则子表单“应用规则”，绝不误触外层保存安全策略并丢弃草稿。
    await userEvent.type(screen.getByLabelText("规则说明"), "允许运行本地测试{enter}");
    expect(savedPolicies).toHaveLength(0);
    expect(screen.getByText(/允许运行本地测试/)).toBeInTheDocument();

    // 禁用路径：新增一条、移除一条、再点击“恢复默认”回到 9 条。
    const deniedInput = screen.getByLabelText("新增禁用路径");
    await userEvent.type(deniedInput, "**/*.secret");
    await userEvent.click(screen.getAllByRole("button", { name: "添加" })[0] as HTMLElement);
    const deniedList = screen.getByRole("list", { name: "禁用路径列表" });
    expect(within(deniedList).getByText("**/*.secret")).toBeInTheDocument();

    await userEvent.click(screen.getByRole("button", { name: "移除禁用路径 **/*.pem" }));
    expect(within(deniedList).queryByText("**/*.pem")).toBeNull();

    await userEvent.click(screen.getByRole("button", { name: "恢复默认" }));
    expect(within(deniedList).getAllByRole("listitem")).toHaveLength(9);

    // 提交保存安全策略，且负载绝不包含 enableHighRiskCommandBaseline。
    await userEvent.click(screen.getByRole("button", { name: "保存安全策略" }));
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
      securityPolicy: threeRulesPolicy,
      onSaveSecurityPolicy,
      aboutSlot: null,
    });

    // 展开编辑第 2 条规则（index 1 -> rule-1），再删除第 1 条规则（index 0 -> rule-0）。
    const ruleEditButtons = screen.getAllByRole("button", { name: "编辑" });
    // 前 3 个“编辑”属于连接配置列表，第 4/5/6 个属于 customRules[0..2]。
    await userEvent.click(ruleEditButtons[4] as HTMLElement);
    await userEvent.click(screen.getByRole("button", { name: "删除规则 rule-0" }));

    const reasonInput = screen.getByLabelText("规则说明");
    await userEvent.clear(reasonInput);
    await userEvent.type(reasonInput, "修改文档前必须二次确认");
    await userEvent.click(screen.getByRole("button", { name: "应用规则" }));

    await userEvent.click(screen.getByRole("button", { name: "保存安全策略" }));
    expect(savedPolicies).toHaveLength(1);
    expect(savedPolicies[0]?.customRules.map((r) => [r.id, r.reason])).toEqual([
      ["rule-1", "修改文档前必须二次确认"],
      ["rule-2", "允许 git status"],
    ]);
  });

  it("桌面端加载中/读取失败及浏览器预览模式均禁用写操作并准确提示", () => {
    const { rerender } = renderSettings({
      isDesktop: true,
      runtimeStatus: null,
      runtimeLoading: true,
      runtimeError: null,
      securityPolicy: null,
      securityPolicyLoading: true,
      securityPolicyError: null,
      aboutSlot: null,
    });

    expect(screen.getByText("正在读取连接配置与系统钥匙串状态")).toBeInTheDocument();
    expect(screen.getByText("正在读取持久化安全策略")).toBeInTheDocument();
    expect(screen.getByRole("button", { name: "新增配置" })).toBeDisabled();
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

    const alerts = screen.getAllByRole("alert");
    expect(alerts).toHaveLength(2);
    expect(alerts[0]).toHaveTextContent("无法读取运行时配置：connection.json 权限不足");
    expect(alerts[1]).toHaveTextContent("无法读取安全策略：policy.json 权限不足");
    expect(screen.getByRole("button", { name: "新增配置" })).toBeDisabled();
    expect(screen.getByRole("button", { name: "保存安全策略" })).toBeDisabled();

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
    expect(screen.getByText(/浏览器预览模式未连接系统钥匙串/)).toBeInTheDocument();
    expect(screen.getByText(/浏览器预览模式下不可读取或保存本地安全策略/)).toBeInTheDocument();
    expect(screen.getByRole("button", { name: "新增配置" })).toBeDisabled();
    expect(screen.getByRole("button", { name: "保存安全策略" })).toBeDisabled();
  });
});
