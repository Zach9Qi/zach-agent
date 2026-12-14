import { fireEvent, screen, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { describe, expect, it, vi } from "vitest";

import type { RuntimeStatusDto, SaveProviderProfileInput, SyncProviderModelsInput } from "@/types/ipc-provider";

import type { RefreshProviderModelsOutcome } from "./provider-profile-draft";
import { baseStatus, buildSavedStatus, pasteInto, pickCustomSelectOption, renderSettings } from "./tests/settings-harness.test.helper";

describe("SettingsView 服务商连接配置弹窗与高级参数", () => {
  it("编辑预设：只读预设无协议/URL、留空不传 apiKey、新密钥同步刷新、行内清除更新占位；无首选模型勾选且支持错误留窗", async () => {
    const user = userEvent.setup({ delay: null });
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
          profiles: baseStatus.profiles.map((p) => (p.id === profileId ? { ...p, syncedModels: ["claude-sonnet-4-5", "claude-opus-4-1"] } : p)),
        },
      }),
    );
    const onSyncModels = vi.fn().mockRejectedValueOnce({ code: "PROVIDER_ERROR", message: "上游 /v1/models 返回 502", retryable: true });

    renderSettings({ initialTab: "providers", onSaveProfile, onRefreshModels, onSyncModels, aboutSlot: null });

    await user.click(screen.getByRole("button", { name: "编辑 Anthropic 官方" }));
    let dialog = screen.getByRole("dialog", { name: "编辑服务商：Anthropic 官方" });
    expect(dialog).toHaveAttribute("aria-modal", "true");
    expect(within(dialog).queryByRole("combobox", { name: "服务商" })).toBeNull();
    expect(within(dialog).queryByLabelText("Base URL")).toBeNull();
    expect(within(dialog).getByLabelText("API 密钥")).toHaveAttribute("placeholder", "已配置，留空保持不变");

    expect(within(dialog).queryByRole("button", { name: /^claude-custom-preview/ })).toBeNull();
    await user.click(within(dialog).getByRole("button", { name: "保存配置" }));
    expect("apiKey" in (submitted[0] ?? {})).toBe(false);
    expect("activate" in (submitted[0] ?? {})).toBe(false);
    expect("preferredModel" in (submitted[0] ?? {})).toBe(false);
    expect(onRefreshModels).not.toHaveBeenCalled();

    await user.click(screen.getByRole("button", { name: "编辑 Anthropic 官方" }));
    dialog = screen.getByRole("dialog", { name: "编辑服务商：Anthropic 官方" });
    await pasteInto(user, within(dialog).getByLabelText("API 密钥"), "sk-ant-new-999");
    await user.click(within(dialog).getByRole("button", { name: "保存配置" }));
    expect(onRefreshModels).toHaveBeenCalledWith("ant-main");
    expect(await screen.findByRole("status")).toHaveTextContent("配置已保存，已同步 2 个模型");

    await user.click(screen.getByRole("button", { name: "编辑 Anthropic 官方" }));
    dialog = screen.getByRole("dialog", { name: "编辑服务商：Anthropic 官方" });
    await user.click(within(dialog).getByRole("button", { name: "同步模型" }));
    expect(await within(dialog).findByRole("alert")).toHaveTextContent("上游 /v1/models 返回 502");

    await user.click(within(dialog).getByRole("button", { name: "清除" }));
    expect(submitted[2]).toMatchObject({ id: "ant-main", preset: "anthropic", clearApiKey: true });
    expect(within(dialog).getByLabelText("API 密钥")).toHaveAttribute("placeholder", "输入 API 密钥");
    expect(within(dialog).queryByRole("button", { name: "清除" })).toBeNull();

    onSaveProfile.mockRejectedValueOnce({ code: "CREDENTIAL_ERROR", message: "钥匙串拒绝", retryable: false });
    await user.click(screen.getByRole("button", { name: "取消" }));
    await user.click(screen.getByRole("button", { name: "编辑 Anthropic 公司中转" }));
    dialog = screen.getByRole("dialog", { name: "编辑服务商：Anthropic 公司中转" });
    await user.click(within(dialog).getByRole("button", { name: "保存配置" }));
    expect(await within(dialog).findByRole("alert")).toHaveTextContent("钥匙串拒绝");
  });

  it("自定义非法 URL 报错留窗；删除二次确认默认聚焦取消并支持重试；保存与删除异步期锁弹窗", async () => {
    const user = userEvent.setup({ delay: null });
    let resolveSave!: (s: RuntimeStatusDto) => void;
    let resolveDelete!: () => void;
    const onSaveProfile = vi
      .fn()
      .mockRejectedValueOnce({ code: "INVALID_INPUT", message: "baseUrl 仅允许 http:// 或 https:// 协议", retryable: false })
      .mockImplementationOnce(() => new Promise<RuntimeStatusDto>((r) => { resolveSave = r; }));
    const onDeleteProfile = vi
      .fn()
      .mockRejectedValueOnce({ code: "CREDENTIAL_ERROR", message: "钥匙串清理失败", retryable: true })
      .mockImplementationOnce(() => new Promise<void>((r) => { resolveDelete = r; }));

    renderSettings({ initialTab: "providers", onSaveProfile, onDeleteProfile, aboutSlot: null });

    await user.click(screen.getByRole("button", { name: "编辑 OpenAI Chat 网关" }));
    let editor = screen.getByRole("dialog", { name: "编辑服务商：OpenAI Chat 网关" });
    await user.clear(within(editor).getByLabelText("Base URL"));
    await pasteInto(user, within(editor).getByLabelText("Base URL"), "file:///etc/passwd");
    await user.click(within(editor).getByRole("button", { name: "保存配置" }));
    expect(await within(editor).findByRole("alert")).toHaveTextContent("baseUrl 仅允许 http://");
    await user.click(within(editor).getByRole("button", { name: "取消" }));

    // 异步保存锁定关闭、Escape 与遮罩点击
    await user.click(screen.getByRole("button", { name: "编辑 Anthropic 官方" }));
    editor = screen.getByRole("dialog", { name: "编辑服务商：Anthropic 官方" });
    await user.click(within(editor).getByRole("button", { name: "保存配置" }));
    expect(within(editor).getByRole("button", { name: "保存中..." })).toBeDisabled();
    expect(within(editor).getByRole("button", { name: "关闭对话框" })).toBeDisabled();
    await user.keyboard("{Escape}");
    await user.click(editor.parentElement as HTMLElement);
    expect(screen.getByRole("dialog", { name: "编辑服务商：Anthropic 官方" })).toBeInTheDocument();
    resolveSave(baseStatus);
    await vi.waitFor(() => { expect(screen.queryByRole("dialog")).toBeNull(); });

    // 删除二次确认聚焦取消（不再提示全局“正在使用此服务商”） -> 失败留窗 -> 重试锁定直到解决
    await user.click(screen.getByRole("button", { name: "删除 Anthropic 官方" }));
    const confirm1 = screen.getByRole("dialog", { name: "删除服务商" });
    expect(within(confirm1).getByRole("button", { name: "取消" })).toHaveFocus();
    expect(within(confirm1).queryByText(/当前正在使用此服务商/)).toBeNull();
    await user.click(within(confirm1).getByRole("button", { name: "确认删除" }));
    expect(await within(confirm1).findByRole("alert")).toHaveTextContent("钥匙串清理失败");

    await user.click(within(confirm1).getByRole("button", { name: "确认删除" }));
    expect(within(confirm1).getByRole("button", { name: "删除中..." })).toBeDisabled();
    await user.keyboard("{Escape}");
    expect(screen.getByRole("dialog", { name: "删除服务商" })).toBeInTheDocument();
    resolveDelete();
    await vi.waitFor(() => { expect(screen.queryByRole("dialog")).toBeNull(); });
    expect(screen.getByRole("status")).toHaveTextContent("已删除服务商并清除密钥");
  });

  it("预设与自定义三协议切换、高级区显隐与校验自动展开、同步/筛选模型及改主机行内清除顺序", async () => {
    const user = userEvent.setup({ delay: null });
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

    // 1. 新建自定义三协议与手动/同步/筛选模型（筛选 Enter 不误提交）
    await user.click(screen.getByRole("button", { name: "添加服务商" }));
    let dialog = screen.getByRole("dialog", { name: "添加服务商" });
    await pickCustomSelectOption(user, "服务商", "智谱");
    expect(within(dialog).queryByRole("button", { name: "同步模型" })).toBeNull();
    expect(within(dialog).getByRole("list", { name: "模型列表" })).toHaveTextContent("glm-5.4");

    await pickCustomSelectOption(user, "服务商", "自定义");
    await pasteInto(user, within(dialog).getByLabelText("配置名称"), "OpenAI Chat 备用");
    await pickCustomSelectOption(user, "接口类型", "OpenAI Chat Completions");
    const advToggle = within(dialog).getByRole("button", { name: /高级选项/ });
    expect(advToggle).toHaveAttribute("aria-expanded", "false");
    await user.click(advToggle);
    expect(within(dialog).getByRole("switch", { name: "流式用量统计" })).toHaveAttribute("aria-checked", "true");
    await user.click(within(dialog).getByRole("switch", { name: "流式用量统计" }));
    await pasteInto(user, within(dialog).getByLabelText("Base URL"), "https://gateway.example.com");

    const manualInput = within(dialog).getByLabelText("手动添加模型");
    await pasteInto(user, manualInput, "my-custom-o4");
    fireEvent.keyDown(manualInput, { key: "Enter", isComposing: true });
    await user.click(within(dialog).getByRole("button", { name: "添加" }));
    await pasteInto(user, within(dialog).getByLabelText("API 密钥"), "sk-openai-temp");
    await user.click(within(dialog).getByRole("button", { name: "同步模型" }));
    expect(syncedInputs[0]?.custom).toEqual({ protocol: "openai_chat_completions", baseUrl: "https://gateway.example.com", includeUsage: false });

    await pasteInto(user, within(dialog).getByLabelText("筛选可用模型"), "custom");
    await user.keyboard("{Enter}");
    expect(savedInputs).toHaveLength(0);
    await user.clear(within(dialog).getByLabelText("筛选可用模型"));
    await user.click(within(dialog).getByRole("button", { name: "移除模型 gpt-5-mini" }));
    await user.click(within(dialog).getByRole("button", { name: "保存配置" }));
    expect(savedInputs[0]).toMatchObject({ name: "OpenAI Chat 备用", syncedModels: ["gpt-5"], customModels: ["my-custom-o4"] });

    // 2. Anthropic 高级折叠：错误自动展开暴露校验，认证模式 Bearer Token
    await user.click(screen.getByRole("button", { name: "编辑 Anthropic 公司中转" }));
    dialog = screen.getByRole("dialog", { name: "编辑服务商：Anthropic 公司中转" });
    const relayAdv = within(dialog).getByRole("button", { name: /高级选项/ });
    await user.click(relayAdv);
    await user.clear(within(dialog).getByLabelText("最大输出 Token"));
    await pasteInto(user, within(dialog).getByLabelText("最大输出 Token"), "0");
    await user.click(relayAdv);
    expect(relayAdv).toHaveAttribute("aria-expanded", "false");
    await user.click(within(dialog).getByRole("button", { name: "保存配置" }));
    expect(relayAdv).toHaveAttribute("aria-expanded", "true");
    expect(within(dialog).getByRole("alert")).toHaveTextContent("最大输出 Token");
    await user.clear(within(dialog).getByLabelText("最大输出 Token"));
    await user.click(within(dialog).getByRole("button", { name: "保存配置" }));
    expect(savedInputs[1]?.maxOutputTokens).toBeNull();

    // 3. 改主机后点击行内“清除”传旧快照，随后保存传新地址与 clearApiKey
    await user.click(screen.getByRole("button", { name: "编辑 OpenAI Chat 网关" }));
    dialog = screen.getByRole("dialog", { name: "编辑服务商：OpenAI Chat 网关" });
    await user.clear(within(dialog).getByLabelText("Base URL"));
    await pasteInto(user, within(dialog).getByLabelText("Base URL"), "https://migrated.example.com");
    await user.click(within(dialog).getByRole("button", { name: "保存配置" }));
    expect(within(dialog).getByRole("alert")).toHaveTextContent("修改服务地址的主机后须重新填写或清除 API 密钥");

    await user.click(within(dialog).getByRole("button", { name: "清除" }));
    expect(savedInputs[2]).toMatchObject({ id: "chat-gateway", custom: { baseUrl: "https://chat-gw.example.com" }, clearApiKey: true });
    await user.click(within(dialog).getByRole("button", { name: "保存配置" }));
    expect(savedInputs[3]).toMatchObject({ id: "chat-gateway", custom: { baseUrl: "https://migrated.example.com" }, clearApiKey: true });
  });

  it("模型视觉标识三态显隐、覆写预览/恢复默认/同步清理与被筛选隐藏的非法覆写自动清筛定位", async () => {
    const user = userEvent.setup({ delay: null });
    const submitted: SaveProviderProfileInput[] = [];
    const metaStatus: RuntimeStatusDto = {
      ...baseStatus,
      profiles: baseStatus.profiles.map((p) =>
        p.id === "ant-main"
          ? {
              ...p,
              modelOverrides: { "claude-sonnet-4-5": { contextWindow: 200_000 } },
              resolvedModels: {
                "claude-sonnet-4-5": {
                  contextWindow: 200_000,
                  pricing: { inputPerMillion: 3, outputPerMillion: 15 },
                  supportsVision: true,
                },
                "claude-3-7-sonnet": { contextWindow: 200_000, supportsVision: false },
                "claude-custom-preview": { contextWindow: 200_000 },
              },
            }
          : p,
      ),
    };
    const onSaveProfile = vi.fn(async (input: SaveProviderProfileInput) => {
      submitted.push(input);
      return buildSavedStatus(metaStatus, input);
    });
    const onSyncModels = vi.fn().mockResolvedValue({
      models: ["claude-sonnet-4-5", "claude-opus-4-1"],
      resolvedModels: {
        "claude-sonnet-4-5": {
          contextWindow: 1_000_000,
          pricing: { inputPerMillion: 3, outputPerMillion: 15 },
          supportsVision: true,
        },
        "claude-opus-4-1": {
          contextWindow: 200_000,
          pricing: { inputPerMillion: 15, outputPerMillion: 75 },
          supportsVision: true,
        },
      },
    });
    renderSettings({ initialTab: "providers", runtimeStatus: metaStatus, onSaveProfile, onSyncModels, aboutSlot: null });

    await user.click(screen.getByRole("button", { name: "编辑 Anthropic 官方" }));
    const dialog = screen.getByRole("dialog", { name: "编辑服务商：Anthropic 官方" });
    const modelList = within(dialog).getByRole("list", { name: "模型列表" });

    // 仅 supportsVision === true 显示视觉图标；false 与 undefined 留空不显示
    const items = within(modelList).getAllByRole("listitem");
    expect(within(items[0] as HTMLElement).getByRole("img", { name: "支持视觉" })).toBeVisible();
    expect(within(items[1] as HTMLElement).queryByRole("img", { name: "支持视觉" })).toBeNull();
    expect(within(items[2] as HTMLElement).queryByRole("img", { name: "支持视觉" })).toBeNull();
    expect(within(dialog).getByRole("button", { name: "设置模型 claude-3-7-sonnet 覆写（200k）" })).toHaveAttribute(
      "title",
      expect.stringContaining("不支持视觉"),
    );

    // 编辑 3.7 覆写（不含展示名称输入与视觉开关），回车收起不提交外层；恢复默认并 Escape 仅回焦触发按钮
    await user.click(within(dialog).getByRole("button", { name: "设置模型 claude-3-7-sonnet 覆写（200k）" }));
    expect(within(dialog).queryByLabelText("展示名称")).toBeNull();
    await pasteInto(user, within(dialog).getByLabelText("上下文窗口"), "512000");
    await user.keyboard("{Enter}");
    expect(onSaveProfile).not.toHaveBeenCalled();
    expect(within(dialog).getByRole("button", { name: "设置模型 claude-3-7-sonnet 覆写（512k）" })).toBeVisible();

    const sonnetBtn = within(dialog).getByRole("button", { name: "设置模型 claude-sonnet-4-5 覆写（200k）" });
    await user.click(sonnetBtn);
    await user.click(within(dialog).getByRole("button", { name: "恢复默认" }));
    await user.keyboard("{Escape}");
    expect(within(dialog).getByRole("button", { name: "设置模型 claude-sonnet-4-5 覆写" })).toHaveFocus();

    // 被筛选隐藏的非法半填单价，提交时自动清筛并报错定位
    await user.click(within(dialog).getByRole("button", { name: "设置模型 claude-custom-preview 覆写（200k）" }));
    await pasteInto(user, within(dialog).getByLabelText("输入单价 ($/1M)"), "1.5");
    await user.click(within(dialog).getByRole("button", { name: "完成" }));
    const filterInput = within(dialog).getByLabelText("筛选可用模型");
    await pasteInto(user, filterInput, "sonnet");
    expect(within(modelList).queryByText("claude-custom-preview")).toBeNull();

    await user.click(within(dialog).getByRole("button", { name: "保存配置" }));
    expect(filterInput).toHaveValue("");
    expect(within(dialog).getByRole("alert")).toHaveTextContent("claude-custom-preview");

    await pasteInto(user, within(dialog).getByLabelText("输出单价 ($/1M)"), "6");
    await user.click(within(dialog).getByRole("button", { name: "同步模型" }));
    expect(within(modelList).getAllByRole("img", { name: "支持视觉" })).toHaveLength(2);
    expect(within(modelList).queryByText("claude-3-7-sonnet")).toBeNull();

    await user.click(within(dialog).getByRole("button", { name: "保存配置" }));
    expect(submitted[0]?.modelOverrides).toEqual({
      "claude-custom-preview": { pricing: { inputPerMillion: 1.5, outputPerMillion: 6 } },
    });
  });
});
