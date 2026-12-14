import { act, screen, waitFor, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { describe, expect, it, vi } from "vitest";

import type { ProviderProfileDto, RuntimeStatusDto, SaveProviderProfileInput } from "@/types/ipc-provider";

import type { RefreshProviderModelsOutcome } from "./provider-profile-draft";
import { baseStatus, buildSavedStatus, pasteInto, pickCustomSelectOption, renderSettings } from "./tests/settings-harness.test.helper";

const customGw = (
  overrides: Partial<Omit<ProviderProfileDto, "custom">> & { custom?: ProviderProfileDto["custom"] | undefined },
): ProviderProfileDto => {
  const { custom, ...rest } = overrides;
  return {
    id: "gw-1",
    name: "自用网关",
    preset: "custom",
    protocol: "openai_chat_completions",
    baseUrl: "https://a.example.com",
    maxOutputTokens: null,
    syncedModels: [],
    customModels: [],
    supportsModelListing: true,
    apiKeyConfigured: true,
    modelOverrides: {},
    resolvedModels: {},
    ...rest,
    ...(custom !== undefined ? { custom } : {}),
  };
};

describe("SettingsView 模型广场、按需同步与独立模型测试区", () => {
  it("保存后按需同步反馈：进行中/成功条数/失败 role=alert/不调用与只改名/stale 不覆写", async () => {
    const user = userEvent.setup({ delay: null });
    let resolveFirstRefresh!: (outcome: RefreshProviderModelsOutcome) => void;
    const onSaveProfile = vi.fn(async (input: SaveProviderProfileInput) => buildSavedStatus(baseStatus, input));
    const onRefreshModels = vi.fn(
      () => new Promise<RefreshProviderModelsOutcome>((resolve) => { resolveFirstRefresh = resolve; }),
    );
    renderSettings({ initialTab: "providers", onSaveProfile, onRefreshModels, aboutSlot: null });

    await user.click(screen.getByRole("button", { name: "添加服务商" }));
    let dialog = screen.getByRole("dialog", { name: "添加服务商" });
    await pickCustomSelectOption(user, "服务商", "DeepSeek");
    await pasteInto(user, within(dialog).getByLabelText("API 密钥"), "sk-ds-1");
    await user.click(within(dialog).getByRole("button", { name: "保存配置" }));
    expect(screen.getByRole("status")).toHaveTextContent("配置已保存，正在同步模型…");
    expect(onRefreshModels).toHaveBeenCalledWith("deepseek-1");

    const refreshed = buildSavedStatus(baseStatus, { id: "deepseek-1", name: "DeepSeek", preset: "deepseek", syncedModels: ["deepseek-chat", "deepseek-reasoner"], customModels: [], apiKey: "sk-ds-1", modelOverrides: {} });
    resolveFirstRefresh({ status: "updated", runtimeStatus: refreshed });
    await waitFor(() => { expect(screen.getByRole("status")).toHaveTextContent("配置已保存，已同步 2 个模型"); });

    // 无密钥、不支持列模型（智谱）、只改名均不触发同步刷新
    for (const preset of ["DeepSeek", "智谱"] as const) {
      await user.click(screen.getByRole("button", { name: "添加服务商" }));
      dialog = screen.getByRole("dialog", { name: "添加服务商" });
      await pickCustomSelectOption(user, "服务商", preset);
      if (preset === "智谱") await pasteInto(user, within(dialog).getByLabelText("API 密钥"), "sk-zp-1");
      await user.click(within(dialog).getByRole("button", { name: "保存配置" }));
    }
    await user.click(screen.getByRole("button", { name: "编辑 Anthropic 官方" }));
    dialog = screen.getByRole("dialog", { name: "编辑服务商：Anthropic 官方" });
    await user.clear(within(dialog).getByLabelText("配置名称"));
    await pasteInto(user, within(dialog).getByLabelText("配置名称"), "Anthropic 改名");
    await user.click(within(dialog).getByRole("button", { name: "保存配置" }));
    expect(onRefreshModels).toHaveBeenCalledTimes(1);

    onRefreshModels.mockResolvedValueOnce({ status: "error", error: { code: "PROVIDER_ERROR", message: "HTTP 401 未授权", retryable: false } });
    await user.click(screen.getByRole("button", { name: "编辑 Anthropic 官方" }));
    dialog = screen.getByRole("dialog", { name: "编辑服务商：Anthropic 官方" });
    await pasteInto(user, within(dialog).getByLabelText("API 密钥"), "sk-bad");
    await user.click(within(dialog).getByRole("button", { name: "保存配置" }));
    expect(await screen.findByRole("alert")).toHaveTextContent("HTTP 401 未授权");

    onRefreshModels.mockResolvedValueOnce({ status: "stale" });
    await user.click(screen.getByRole("button", { name: "编辑 Anthropic 官方" }));
    dialog = screen.getByRole("dialog", { name: "编辑服务商：Anthropic 官方" });
    await pasteInto(user, within(dialog).getByLabelText("API 密钥"), "sk-stale");
    await user.click(within(dialog).getByRole("button", { name: "保存配置" }));
    expect(screen.queryByRole("alert")).toBeNull();
    expect(screen.getByRole("status")).toHaveTextContent("配置已保存，正在同步模型…");
  });

  it("服务商卡片单层摘要、行内刷新、快速添加与空态控制", async () => {
    const user = userEvent.setup({ delay: null });
    const many = Array.from({ length: 18 }, (_, i) => `openrouter-model-${i + 1}`);
    const multiStatus: RuntimeStatusDto = {
      ...baseStatus,
      activeProfileId: "or-main",
      activeModel: "openrouter-model-2",
      profiles: [
        customGw({ id: "or-main", name: "OpenRouter 聚合", preset: "openrouter", baseUrl: "https://openrouter.ai/api", syncedModels: many, customModels: ["my-custom-lora"] }),
        ...(baseStatus.profiles[2] ? [baseStatus.profiles[2]] : []),
      ],
    };
    const onRefreshModels = vi
      .fn()
      .mockResolvedValueOnce({ status: "updated", runtimeStatus: { ...multiStatus, profiles: multiStatus.profiles.map((p) => (p.id === "or-main" ? { ...p, syncedModels: ["refreshed-model-1"] } : p)) } })
      .mockResolvedValueOnce({ status: "error", error: { code: "PROVIDER_ERROR", message: "拉取超时", retryable: true } });

    const { unmount } = renderSettings({ initialTab: "providers", runtimeStatus: multiStatus, onRefreshModels, aboutSlot: null });
    const orCard = screen.getByRole("article", { name: "OpenRouter 聚合" });
    expect(orCard).not.toHaveTextContent("openrouter.ai");
    expect(orCard).not.toHaveTextContent("使用中");
    expect(orCard).not.toHaveTextContent("openrouter-model-2");
    expect(orCard).toHaveTextContent("19 个模型");
    expect(within(orCard).queryByRole("button", { name: /展开|收起/ })).toBeNull();
    expect(screen.getByRole("article", { name: "OpenAI Chat 网关" })).toHaveTextContent("chat-gw.example.com");

    const testRegion = screen.getByRole("region", { name: "模型测试" });
    const testList = within(testRegion).getByRole("list", { name: "待测模型列表" });
    expect(within(testRegion).getByText("20 个模型")).toBeVisible();

    const filterGroup = within(testRegion).getByRole("group", { name: "按服务商筛选待测模型" });
    await user.click(within(filterGroup).getByRole("button", { name: /OpenAI Chat 网关/ }));
    expect(within(testList).getAllByRole("listitem")).toHaveLength(1);
    expect(within(testList).getByText("deepseek-chat")).toBeVisible();

    await user.click(within(filterGroup).getByRole("button", { name: /全部/ }));
    const modelSearch = within(testRegion).getByRole("searchbox", { name: "搜索待测模型" });
    await pasteInto(user, modelSearch, "model-18");
    expect(within(testList).getByText("openrouter-model-18")).toBeVisible();
    await user.clear(modelSearch);
    await pasteInto(user, modelSearch, "no-such");
    await user.click(within(testRegion).getByRole("button", { name: "清空筛选" }));
    expect(within(testRegion).getByText("20 个模型")).toBeVisible();

    await user.click(within(orCard).getByRole("button", { name: "刷新 OpenRouter 聚合 模型列表" }));
    expect(await screen.findByRole("status")).toHaveTextContent("「OpenRouter 聚合」已同步 1 个模型");
    await user.click(within(orCard).getByRole("button", { name: "刷新 OpenRouter 聚合 模型列表" }));
    expect(await screen.findByRole("alert")).toHaveTextContent("拉取超时");

    // 分组顺序：已添加服务商 -> 快速添加 -> 默认模型与思考 -> 模型测试
    const quickAddHeading = screen.getByRole("heading", { level: 2, name: "快速添加" });
    const defaultModelGroup = screen.getByRole("group", { name: "默认模型与思考" });
    expect(
      quickAddHeading.compareDocumentPosition(defaultModelGroup) &
        Node.DOCUMENT_POSITION_FOLLOWING,
    ).toBe(Node.DOCUMENT_POSITION_FOLLOWING);
    expect(
      defaultModelGroup.compareDocumentPosition(testRegion) &
        Node.DOCUMENT_POSITION_FOLLOWING,
    ).toBe(Node.DOCUMENT_POSITION_FOLLOWING);
    await user.click(screen.getByRole("button", { name: "DeepSeek" }));
    expect(within(screen.getByRole("dialog", { name: "添加服务商" })).getByLabelText("配置名称")).toHaveValue("DeepSeek");
    await user.click(within(screen.getByRole("dialog", { name: "添加服务商" })).getByRole("button", { name: "取消" }));
    unmount();

    // 零配置与零模型空态：「默认模型与思考」始终常驻显示
    const uEmpty = renderSettings({ initialTab: "providers", runtimeStatus: { ...baseStatus, activeProfileId: null, activeModel: null, profiles: [] }, aboutSlot: null });
    expect(screen.queryByRole("region", { name: "模型测试" })).toBeNull();
    expect(screen.getByRole("group", { name: "默认模型与思考" })).toBeVisible();
    uEmpty.unmount();

    const nokeyProfile = customGw({
      id: "p1",
      name: "无模型网关",
      baseUrl: "https://empty-gw.example.com:8443/v1",
      custom: { protocol: "openai_chat_completions", baseUrl: "https://empty-gw.example.com:8443/v1" },
      apiKeyConfigured: false,
    });
    renderSettings({
      initialTab: "providers",
      runtimeStatus: { ...baseStatus, activeProfileId: "p1", activeModel: null, profiles: [nokeyProfile] },
      aboutSlot: null,
    });
    const nokeyCard = screen.getByRole("article", { name: "无模型网关" });
    expect(within(nokeyCard).getByText("未配密钥")).toBeVisible();
    expect(nokeyCard).toHaveTextContent("empty-gw.example.com:8443");
    expect(within(screen.getByRole("region", { name: "模型测试" })).getByRole("button", { name: "批量测试" })).toBeDisabled();
  });

  it("独立模型测试区支持多选有限并发批量测试、停止队列、重试失败与单处报错", async () => {
    const user = userEvent.setup({ delay: null });
    const sixModels = Array.from({ length: 6 }, (_, i) => `claude-batch-${i + 1}`);
    const batchStatus: RuntimeStatusDto = {
      ...baseStatus,
      activeProfileId: "ant-batch",
      activeModel: "claude-batch-1",
      profiles: [{ id: "ant-batch", name: "批量测试节点", preset: "anthropic", protocol: "anthropic_messages", baseUrl: "https://api.anthropic.com", maxOutputTokens: null, syncedModels: sixModels, customModels: [], supportsModelListing: true, apiKeyConfigured: true, modelOverrides: {}, resolvedModels: {} }],
    };
    const pendingProbes: Array<{ model: string; resolve: (res: { model: string; latencyMs: number }) => void; reject: (err: unknown) => void }> = [];
    const onTestModel = vi.fn(
      (input: { model: string }) => new Promise<{ model: string; latencyMs: number }>((resolve, reject) => { pendingProbes.push({ model: input.model, resolve, reject }); }),
    );
    renderSettings({ initialTab: "providers", runtimeStatus: batchStatus, onTestModel, aboutSlot: null });

    const testRegion = screen.getByRole("region", { name: "模型测试" });
    expect(within(testRegion).getByRole("button", { name: "批量测试" })).toBeDisabled();
    await user.click(within(testRegion).getByRole("checkbox", { name: "全选当前列表模型" }));
    await user.click(within(testRegion).getByRole("button", { name: "批量测试 (6)" }));

    expect(pendingProbes).toHaveLength(4);
    expect(within(testRegion).getAllByText("测试中")).toHaveLength(4);
    expect(within(testRegion).getAllByText("排队中")).toHaveLength(2);

    await act(async () => {
      pendingProbes[0]?.resolve({ model: "claude-batch-1", latencyMs: 120 });
      pendingProbes[1]?.reject({ code: "PROVIDER_ERROR", message: "模型 claude-batch-2 不可用（404）", retryable: false });
      await Promise.resolve();
    });
    expect(await within(testRegion).findByText("已连通 · 120ms")).toBeVisible();
    expect(within(testRegion).getByRole("alert")).toHaveTextContent("模型 claude-batch-2 不可用（404）");
    expect(within(testRegion).queryByText("连接失败")).toBeNull();
    expect(pendingProbes).toHaveLength(6);

    await user.click(within(testRegion).getByRole("button", { name: "停止测试" }));
    expect(within(testRegion).queryByText("测试中")).toBeNull();
    await act(async () => {
      pendingProbes[2]?.resolve({ model: "claude-batch-3", latencyMs: 777 });
      await Promise.resolve();
    });
    expect(within(testRegion).queryByText("已连通 · 777ms")).toBeNull();

    await user.click(within(testRegion).getByRole("button", { name: "重试失败 (1)" }));
    expect(pendingProbes).toHaveLength(7);
    await act(async () => {
      pendingProbes[6]?.resolve({ model: "claude-batch-2", latencyMs: 1_450 });
      await Promise.resolve();
    });
    expect(await within(testRegion).findByText("已连通 · 1.5s")).toBeVisible();
    expect(within(testRegion).queryByRole("alert")).toBeNull();

    await user.click(within(testRegion).getByRole("button", { name: "清空结果" }));
    await user.click(within(testRegion).getByRole("button", { name: "清空选择" }));
    expect(within(testRegion).getByRole("button", { name: "批量测试" })).toBeDisabled();
  });

  it("多服务商并发单方失效释放队列，清除密钥/保存丢弃迟到响应，同名服务商展示主机名区分与卡片统一极简摘要", async () => {
    const user = userEvent.setup({ delay: null });
    const pendingProbes: Array<{ profileId?: string | null; model: string; resolve: (res: { model: string; latencyMs: number }) => void }> = [];
    const onTestModel = vi.fn(
      (input: { profileId?: string | null; model: string }) =>
        new Promise<{ model: string; latencyMs: number }>((resolve) => {
          pendingProbes.push({ ...(input.profileId !== undefined ? { profileId: input.profileId } : {}), model: input.model, resolve });
        }),
    );

    const { unmount } = renderSettings({ initialTab: "providers", onTestModel, aboutSlot: null });
    const testRegion = screen.getByRole("region", { name: "模型测试" });
    const testList = within(testRegion).getByRole("list", { name: "待测模型列表" });
    expect(within(testList).getByRole("checkbox", { name: "选择 Anthropic 官方 的 claude-sonnet-4-5" }).closest("li")).toHaveTextContent("Anthropic 官方");
    expect(within(testList).getByRole("checkbox", { name: "选择 Anthropic 公司中转 的 claude-sonnet-4-5" }).closest("li")).toHaveTextContent("Anthropic 公司中转");

    await user.click(within(testRegion).getByRole("checkbox", { name: "选择 Anthropic 官方 的 claude-sonnet-4-5" }));
    await user.click(within(testRegion).getByRole("checkbox", { name: "选择 OpenAI Chat 网关 的 deepseek-chat" }));
    await user.click(within(testRegion).getByRole("button", { name: "批量测试 (2)" }));

    await user.click(screen.getByRole("button", { name: "编辑 Anthropic 官方" }));
    await user.click(within(screen.getByRole("dialog")).getByRole("button", { name: "清除" }));
    await user.click(within(screen.getByRole("dialog")).getByRole("button", { name: "取消" }));

    await act(async () => {
      pendingProbes.find((p) => p.profileId === "chat-gateway")?.resolve({ model: "deepseek-chat", latencyMs: 132 });
      await Promise.resolve();
    });
    expect(await within(testRegion).findByText("已连通 · 132ms")).toBeVisible();
    expect(within(testRegion).queryByRole("button", { name: "停止测试" })).toBeNull();
    await act(async () => {
      pendingProbes.find((p) => p.profileId === "ant-main")?.resolve({ model: "claude-sonnet-4-5", latencyMs: 999 });
      await Promise.resolve();
    });
    expect(within(testRegion).queryByText("已连通 · 999ms")).toBeNull();
    unmount();

    // 同名服务商主机区分 + 卡片统一极简摘要（单模型与激活服务商均不额外展示使用中徽章或模型详情）
    const richStatus: RuntimeStatusDto = {
      ...baseStatus,
      activeProfileId: "dup-a",
      activeModel: "claude-sonnet-4-5",
      profiles: [
        customGw({
          id: "dup-a",
          baseUrl: "https://a.example.com",
          custom: { protocol: "openai_chat_completions", baseUrl: "https://a.example.com" },
          syncedModels: ["claude-sonnet-4-5"],
          resolvedModels: { "claude-sonnet-4-5": { contextWindow: 1_000_000, pricing: { inputPerMillion: 3, outputPerMillion: 15 }, supportsVision: true } },
        }),
        customGw({
          id: "dup-b",
          baseUrl: "https://b.example.com",
          custom: { protocol: "openai_chat_completions", baseUrl: "https://b.example.com" },
          syncedModels: ["claude-sonnet-4-5"],
        }),
      ],
    };
    renderSettings({ initialTab: "providers", runtimeStatus: richStatus, aboutSlot: null });
    const r2 = screen.getByRole("region", { name: "模型测试" });
    expect(within(within(r2).getByRole("group", { name: "按服务商筛选待测模型" })).getByRole("button", { name: /自用网关 · a\.example\.com/ })).toBeVisible();
    await pasteInto(user, within(r2).getByRole("searchbox", { name: "搜索待测模型" }), "a.example.com");
    expect(within(r2).getByRole("checkbox", { name: "选择 自用网关 · a.example.com 的 claude-sonnet-4-5" })).toBeVisible();
    expect(within(r2).queryByRole("checkbox", { name: "选择 自用网关 · b.example.com 的 claude-sonnet-4-5" })).toBeNull();

    const cards = screen.getAllByRole("article", { name: "自用网关" });
    expect(cards[0]).toHaveTextContent("1 个模型 · a.example.com");
    expect(cards[0]).not.toHaveTextContent("使用中");
    expect(cards[0]).not.toHaveTextContent("claude-sonnet-4-5");
    expect(within(cards[0] as HTMLElement).queryByRole("img", { name: "支持视觉" })).toBeNull();
    expect(within(cards[0] as HTMLElement).queryByText("1M")).toBeNull();
  });
});
