import { fireEvent, screen, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { describe, expect, it, vi } from "vitest";

import type { RuntimeStatusDto, SaveProviderProfileInput, SyncProviderModelsInput } from "@/types/ipc-provider";

import type { RefreshProviderModelsOutcome } from "./provider-profile-draft";
import {
  baseStatus,
  buildSavedStatus,
  pasteInto,
  pickCustomSelectOption,
  renderSettings,
} from "./tests/settings-harness.test.helper";

describe("SettingsView 服务商连接配置弹窗与高级参数", () => {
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
    await pasteInto(user, within(editorDialog).getByLabelText("API 密钥"), "sk-ant-new-secret-999");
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
    await pasteInto(user, urlInput, "file:///etc/passwd");
    await user.click(within(editorDialog).getByRole("button", { name: "保存配置" }));

    const alert = await within(editorDialog).findByRole("alert");
    expect(alert).toHaveTextContent("baseUrl 仅允许 http:// 或 https:// 协议");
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
      return { models: ["gpt-5", "gpt-5-mini"], resolvedModels: {} };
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
    await pasteInto(user, within(dialog).getByLabelText("配置名称"), "OpenAI Chat 备用");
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
    await pasteInto(user, within(dialog).getByLabelText("Base URL"), "https://gateway.example.com");

    // 先手动添加一个自定义模型（IME 合成态回车不得误提交），再执行同步，确认自定义模型不被覆盖。
    const manualModelInput = within(dialog).getByLabelText("手动添加模型");
    await pasteInto(user, manualModelInput, "my-custom-o4");
    fireEvent.keyDown(manualModelInput, { key: "Enter", isComposing: true });
    expect(manualModelInput).toHaveValue("my-custom-o4");
    await user.click(within(dialog).getByRole("button", { name: "添加" }));
    await pasteInto(user, within(dialog).getByLabelText("API 密钥"), "sk-openai-temp-key");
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
    await pasteInto(user, maxTokensInput, "0");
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
    await pasteInto(user, reopenedMaxTokensInput, "1000001");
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
    await pasteInto(user, within(dialog).getByLabelText("最大输出 Token"), "16384");
    await user.click(within(dialog).getByRole("button", { name: "保存配置" }));
    expect(submitted).toHaveLength(2);
    expect(submitted[1]?.preset).toBe("anthropic");
    expect(submitted[1]?.custom).toBeUndefined();
    expect(submitted[1]?.maxOutputTokens).toBe(16384);
  });

  it("连接配置弹窗支持点选首选模型，且同步模型、清除密钥与保存安全策略失败时均内联报错并保留草稿可重试", async () => {
    const user = userEvent.setup();
    const submittedProfiles: SaveProviderProfileInput[] = [];
    const onSaveProfile = vi.fn(async (input: SaveProviderProfileInput) => {
      submittedProfiles.push(input);
      return buildSavedStatus(baseStatus, input);
    });
    const onSyncModels = vi
      .fn()
      .mockResolvedValue({ models: ["claude-sonnet-4-5"], resolvedModels: {} });
    const onSaveSecurityPolicy = vi.fn().mockResolvedValue(undefined);

    renderSettings({
      initialTab: "providers",
      onSaveProfile,
      onSyncModels,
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

    // 3. 安全策略即时保存失败时展示内联 role=alert 并回滚乐观态，再次切换成功即保存。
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
        builtinDefaults: expect.objectContaining({ write: "ask" }),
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

    // 4. 编辑已存密钥自定义配置改主机未填新密钥 -> 仅在提交失败时于底栏单处展示 role=alert，不与字段说明重复显示，填入新密钥后放行。
    await user.click(screen.getByRole("button", { name: "编辑 OpenAI Chat 网关" }));
    dialog = screen.getByRole("dialog", { name: "编辑服务商：OpenAI Chat 网关" });
    const urlInput = within(dialog).getByLabelText("Base URL");
    await user.clear(urlInput);
    await pasteInto(user, urlInput, "https://other-gateway.example.com");
    expect(
      within(dialog).queryByText("修改服务地址的主机后须重新填写或清除 API 密钥"),
    ).toBeNull();

    await user.click(within(dialog).getByRole("button", { name: "保存配置" }));
    expect(within(dialog).getByRole("alert")).toHaveTextContent(
      "修改服务地址的主机后须重新填写或清除 API 密钥",
    );
    expect(
      within(dialog).getAllByText("修改服务地址的主机后须重新填写或清除 API 密钥"),
    ).toHaveLength(1);
    expect(submitted).toHaveLength(0);

    await pasteInto(user, within(dialog).getByLabelText("API 密钥"), "sk-new-host-key");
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
    await pasteInto(user, relayUrlInput, "https://relay-v2.example.com");
    await user.click(within(dialog).getByRole("button", { name: "保存配置" }));
    expect(submitted).toHaveLength(2);
    expect(submitted[1]?.clearApiKey).toBe(true);
    expect(submitted[1]?.apiKey).toBeUndefined();
    expect(screen.queryByRole("dialog")).toBeNull();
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
    await pasteInto(user, urlInput, "https://migrated-gateway.example.com");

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
    await pasteInto(user, within(dialog).getByLabelText("配置名称"), "自定义 Anthropic Bearer");
    await pasteInto(user, within(dialog).getByLabelText("Base URL"), "https://ant-custom.example.com");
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
    await pasteInto(user, within(dialog).getByLabelText("配置名称"), "自定义 Chat 关用量");
    await pickCustomSelectOption(user, "接口类型", "OpenAI Chat Completions");
    await pasteInto(user, within(dialog).getByLabelText("Base URL"), "https://chat-custom.example.com");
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

  it("服务商弹窗展示 resolvedModels 元数据与同步后预览，支持全字段覆写编辑、清空及提交定位校验", async () => {
    const user = userEvent.setup();
    const submitted: SaveProviderProfileInput[] = [];
    const statusWithMeta: RuntimeStatusDto = {
      ...baseStatus,
      profiles: baseStatus.profiles.map((p) =>
        p.id === "ant-main"
          ? {
              ...p,
              modelOverrides: { "claude-sonnet-4-5": { contextWindow: 200_000 } },
              resolvedModels: {
                "claude-sonnet-4-5": {
                  displayName: "Claude Sonnet 4.5",
                  contextWindow: 200_000,
                  contextWindowSource: "override",
                  maxOutputTokens: 64_000,
                  pricing: { inputPerMillion: 3, outputPerMillion: 15, cacheReadPerMillion: 0.3 },
                  pricingSource: "catalog",
                },
                "claude-3-7-sonnet": {
                  displayName: "claude-3-7-sonnet",
                  contextWindow: 200_000,
                  contextWindowSource: "catalog_inferred",
                },
                "claude-custom-preview": {
                  contextWindow: 32_768,
                  contextWindowSource: "default",
                },
              },
            }
          : p,
      ),
    };
    const onSaveProfile = vi.fn(async (input: SaveProviderProfileInput) => {
      submitted.push(input);
      return buildSavedStatus(statusWithMeta, input);
    });
    const onSyncModels = vi.fn().mockResolvedValue({
      models: ["claude-sonnet-4-5", "claude-opus-4-1"],
      resolvedModels: {
        "claude-sonnet-4-5": {
          displayName: "Claude Sonnet 4.5",
          contextWindow: 1_000_000,
          contextWindowSource: "catalog",
          pricing: { inputPerMillion: 3, outputPerMillion: 15 },
          pricingSource: "catalog",
        },
        "claude-opus-4-1": {
          displayName: "Claude Opus 4.1",
          contextWindow: 200_000,
          contextWindowSource: "catalog",
          pricing: { inputPerMillion: 15, outputPerMillion: 75 },
          pricingSource: "catalog",
        },
      },
    });

    renderSettings({
      initialTab: "providers",
      runtimeStatus: statusWithMeta,
      onSaveProfile,
      onSyncModels,
      aboutSlot: null,
    });

    await user.click(screen.getByRole("button", { name: "编辑 Anthropic 官方" }));
    const dialog = screen.getByRole("dialog", { name: "编辑服务商：Anthropic 官方" });
    const modelList = within(dialog).getByRole("list", { name: "模型列表" });

    // 1. 列表展示展示名（仅当与模型 ID 不同时展示）、来源语义与百万 Token 美元单价。
    expect(within(modelList).getByText("Claude Sonnet 4.5")).toBeVisible();
    expect(within(modelList).getAllByText("claude-3-7-sonnet")).toHaveLength(1);

    const sonnetBtn = within(dialog).getByRole("button", {
      name: "设置模型 claude-sonnet-4-5 覆写（200k 覆写 · $3 / $15）",
    });
    expect(sonnetBtn).toHaveTextContent("200k 覆写");
    expect(sonnetBtn).toHaveTextContent("$3 / $15");

    const sonnet37Btn = within(dialog).getByRole("button", {
      name: "设置模型 claude-3-7-sonnet 覆写（200k 推断）",
    });
    expect(sonnet37Btn).toHaveTextContent("200k 推断");

    expect(
      within(dialog).getByRole("button", {
        name: "设置模型 claude-custom-preview 覆写（32.8k 默认）",
      }),
    ).toHaveTextContent("32.8k 默认");

    // 2. 展开编辑 displayName、contextWindow、maxOutputTokens 与平面 pricing，回车收起且不提交外层表单。
    await user.click(sonnet37Btn);
    await pasteInto(user, within(dialog).getByLabelText("展示名称"), "Sonnet 3.7 主力");
    await pasteInto(user, within(dialog).getByLabelText("上下文窗口"), "128000");
    await pasteInto(user, within(dialog).getByLabelText("输出 Token 上限"), "32768");
    await pasteInto(user, within(dialog).getByLabelText("输入单价 ($/1M)"), "2.5");
    await pasteInto(user, within(dialog).getByLabelText("输出单价 ($/1M)"), "12.5");
    await pasteInto(user, within(dialog).getByLabelText("缓存读 ($/1M)"), "0.25");
    await user.keyboard("{Enter}");
    expect(submitted).toHaveLength(0);
    expect(within(dialog).queryByLabelText("上下文窗口")).toBeNull();
    expect(within(modelList).getByText("Sonnet 3.7 主力")).toBeVisible();
    expect(
      within(dialog).getByRole("button", {
        name: "设置模型 claude-3-7-sonnet 覆写（128k 覆写 · $2.5 / $12.5）",
      }),
    ).toBeVisible();

    // 3. 点击「恢复默认」清空既有覆写并立即隐去旧覆写，按 Escape 仅收起子行不关闭弹窗。
    await user.click(sonnetBtn);
    await user.click(within(dialog).getByRole("button", { name: "恢复默认" }));
    await user.keyboard("{Escape}");
    expect(screen.getByRole("dialog", { name: "编辑服务商：Anthropic 官方" })).toBeInTheDocument();
    expect(within(dialog).queryByLabelText("上下文窗口")).toBeNull();
    expect(
      within(dialog).getByRole("button", {
        name: "设置模型 claude-sonnet-4-5 覆写（$3 / $15）",
      }),
    ).toHaveFocus();

    // 4. 同步模型后立即预览 SyncProviderModelsResult.resolvedModels 返回的新模型元数据，并保留已编辑自定义模型覆写。
    await user.click(within(dialog).getByRole("button", { name: "同步模型" }));
    expect(within(modelList).getByText("Claude Opus 4.1")).toBeVisible();
    expect(
      within(dialog).getByRole("button", {
        name: "设置模型 claude-opus-4-1 覆写（200k 目录 · $15 / $75）",
      }),
    ).toBeVisible();
    expect(
      within(dialog).getByRole("button", {
        name: "设置模型 claude-sonnet-4-5 覆写（1M 目录 · $3 / $15）",
      }),
    ).toBeVisible();
    // claude-3-7-sonnet 不在同步结果与 customModels 中，已被自动清理。
    expect(within(modelList).queryByText("claude-3-7-sonnet")).toBeNull();

    // 5. 输入不完整单价覆写并收起且被筛选隐藏后提交：阻止提交、清空筛选并自动展开定位报错。
    await user.click(
      within(dialog).getByRole("button", {
        name: "设置模型 claude-custom-preview 覆写（32.8k 默认）",
      }),
    );
    await pasteInto(user, within(dialog).getByLabelText("输入单价 ($/1M)"), "1.5");
    await user.click(within(dialog).getByRole("button", { name: "完成" }));

    const filterInput = within(dialog).getByLabelText("筛选可用模型");
    await pasteInto(user, filterInput, "opus");
    expect(within(modelList).queryByText("claude-custom-preview")).toBeNull();

    await user.click(within(dialog).getByRole("button", { name: "保存配置" }));
    expect(submitted).toHaveLength(0);
    expect(filterInput).toHaveValue("");
    expect(within(dialog).getByRole("alert")).toHaveTextContent("claude-custom-preview");
    expect(within(dialog).getByLabelText("输入单价 ($/1M)")).toHaveValue("1.5");

    // 6. 补全输出单价、设置展示名与窗口后保存，确认提交精确稀疏 modelOverrides 且不含已清空键。
    await pasteInto(user, within(dialog).getByLabelText("展示名称"), "Preview 专属");
    await pasteInto(user, within(dialog).getByLabelText("上下文窗口"), "1000000");
    await pasteInto(user, within(dialog).getByLabelText("输出 Token 上限"), "65536");
    await pasteInto(user, within(dialog).getByLabelText("输出单价 ($/1M)"), "6");
    await pasteInto(user, within(dialog).getByLabelText("缓存写 ($/1M)"), "1.875");
    await user.click(within(dialog).getByRole("button", { name: "保存配置" }));
    expect(submitted).toHaveLength(1);
    expect(submitted[0]?.modelOverrides).toEqual({
      "claude-custom-preview": {
        displayName: "Preview 专属",
        contextWindow: 1_000_000,
        maxOutputTokens: 65_536,
        pricing: {
          inputPerMillion: 1.5,
          outputPerMillion: 6,
          cacheWritePerMillion: 1.875,
        },
      },
    });
    expect(screen.queryByRole("dialog")).toBeNull();
  });
});
