import { act, screen, waitFor, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { describe, expect, it, vi } from "vitest";

import type { RuntimeStatusDto, SaveProviderProfileInput } from "@/types/ipc-provider";

import type { RefreshProviderModelsOutcome } from "./provider-profile-draft";
import {
  baseStatus,
  buildSavedStatus,
  pasteInto,
  pickCustomSelectOption,
  renderSettings,
} from "./tests/settings-harness.test.helper";

describe("SettingsView 模型广场、按需同步与独立模型测试区", () => {
  it("保存后按需同步反馈：进行中/成功条数/失败 role=alert/无密钥或不支持列模型与只改名不调用/stale 不覆写", async () => {
    const user = userEvent.setup({ delay: null });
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
    await pasteInto(user, within(dialog).getByLabelText("API 密钥"), "sk-deepseek-1");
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
      modelOverrides: {},
    });
    resolveFirstRefresh({ status: "updated", runtimeStatus: refreshedStatus });
    await waitFor(() => {
      expect(screen.getByRole("status")).toHaveTextContent("配置已保存，已同步 2 个模型");
    });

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
    await pasteInto(user, within(dialog).getByLabelText("API 密钥"), "sk-zhipu-1");
    await user.click(within(dialog).getByRole("button", { name: "保存配置" }));
    expect(onRefreshModels).toHaveBeenCalledTimes(1);
    expect(screen.getByRole("status")).toHaveTextContent("配置已保存");

    // 4. 编辑已有配置只改名 -> 不调用刷新。
    await user.click(screen.getByRole("button", { name: "编辑 Anthropic 官方" }));
    dialog = screen.getByRole("dialog", { name: "编辑服务商：Anthropic 官方" });
    const nameInput = within(dialog).getByLabelText("配置名称");
    await user.clear(nameInput);
    await pasteInto(user, nameInput, "Anthropic 改名");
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
    await pasteInto(user, within(dialog).getByLabelText("API 密钥"), "sk-ant-bad");
    await user.click(within(dialog).getByRole("button", { name: "保存配置" }));
    expect(onRefreshModels).toHaveBeenCalledTimes(2);
    expect(await screen.findByRole("alert")).toHaveTextContent(
      "配置已保存，但模型同步失败：HTTP 401 未授权。可稍后重试同步或手动添加模型",
    );
    expect(screen.getByRole("article", { name: "Anthropic 官方" })).toBeVisible();

    // 6. 过期刷新返回 { status: "stale" } 时不覆盖页面反馈。
    onRefreshModels.mockResolvedValueOnce({ status: "stale" });
    await user.click(screen.getByRole("button", { name: "编辑 Anthropic 官方" }));
    dialog = screen.getByRole("dialog", { name: "编辑服务商：Anthropic 官方" });
    await pasteInto(user, within(dialog).getByLabelText("API 密钥"), "sk-ant-stale-check");
    await user.click(within(dialog).getByRole("button", { name: "保存配置" }));
    expect(screen.queryByRole("alert")).toBeNull();
    expect(screen.getByRole("status")).toHaveTextContent("配置已保存，正在同步模型…");
  });

  it("服务商卡片单层摘要、行内刷新反馈与独立模型测试区筛选/搜索", async () => {
    const user = userEvent.setup({ delay: null });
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
          supportsModelListing: true,
          apiKeyConfigured: true,
          modelOverrides: {},
          resolvedModels: {},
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

    renderSettings({
      initialTab: "providers",
      runtimeStatus: multiModelStatus,
      onRefreshModels,
      aboutSlot: null,
    });

    const orCard = screen.getByRole("article", { name: "OpenRouter 聚合" });
    expect(orCard.querySelector('svg[data-provider-icon="openrouter"]')).not.toBeNull();
    expect(orCard).not.toHaveTextContent("openrouter.ai");
    expect(within(orCard).queryByRole("button", { name: /展开|收起/ })).toBeNull();
    expect(within(orCard).queryByRole("list")).toBeNull();
    expect(screen.getByRole("article", { name: "OpenAI Chat 网关" })).toHaveTextContent(
      "chat-gw.example.com",
    );

    const testRegion = screen.getByRole("region", { name: "模型测试" });
    const testList = within(testRegion).getByRole("list", { name: "待测模型列表" });
    expect(within(testRegion).getByText("20 个模型")).toBeVisible();

    const filterGroup = within(testRegion).getByRole("group", { name: "按服务商筛选待测模型" });
    await user.click(within(filterGroup).getByRole("button", { name: /OpenAI Chat 网关/ }));
    expect(within(testRegion).getByText("1 / 20")).toBeVisible();
    expect(within(testList).getByText("deepseek-chat")).toBeVisible();
    expect(within(testList).queryByText("openrouter-model-1")).toBeNull();
    const filteredProviderTags = testRegion.querySelectorAll('[data-provider-tag="chat-gateway"]');
    expect(filteredProviderTags).toHaveLength(1);
    expect(filteredProviderTags[0]).toHaveTextContent("OpenAI Chat 网关");

    await user.click(within(filterGroup).getByRole("button", { name: /全部/ }));
    const modelSearch = within(testRegion).getByRole("searchbox", { name: "搜索待测模型" });
    await pasteInto(user, modelSearch, "model-18");
    expect(within(testRegion).getByText("1 / 20")).toBeVisible();
    expect(within(testList).getByText("openrouter-model-18")).toBeVisible();

    await user.clear(modelSearch);
    await pasteInto(user, modelSearch, "no-such-model");
    expect(within(testRegion).getByText("未找到匹配“no-such-model”的模型")).toBeVisible();
    await user.click(within(testRegion).getByRole("button", { name: "清空筛选" }));
    expect(modelSearch).toHaveValue("");
    expect(within(testRegion).getByText("20 个模型")).toBeVisible();

    await user.click(within(orCard).getByRole("button", { name: "刷新 OpenRouter 聚合 模型列表" }));
    expect(onRefreshModels).toHaveBeenCalledWith("or-main");
    expect(await screen.findByRole("status")).toHaveTextContent("「OpenRouter 聚合」已同步 1 个模型");

    onRefreshModels.mockResolvedValueOnce({
      status: "error",
      error: { code: "PROVIDER_ERROR", message: "拉取超时", retryable: true },
    });
    await user.click(within(orCard).getByRole("button", { name: "刷新 OpenRouter 聚合 模型列表" }));
    expect(await screen.findByRole("alert")).toHaveTextContent("拉取超时");
  });

  it("快速添加网格位于测试区上方并预选打开弹窗，零配置空态隐藏模型测试区", async () => {
    const user = userEvent.setup({ delay: null });
    const { unmount } = renderSettings({
      initialTab: "providers",
      aboutSlot: null,
    });

    const testRegion = screen.getByRole("region", { name: "模型测试" });
    const quickAddHeading = screen.getByRole("heading", { level: 2, name: "快速添加" });
    expect(
      quickAddHeading.compareDocumentPosition(testRegion) & Node.DOCUMENT_POSITION_FOLLOWING,
    ).toBe(Node.DOCUMENT_POSITION_FOLLOWING);
    const deepseekQuickBtn = screen.getByRole("button", { name: "DeepSeek" });
    expect(deepseekQuickBtn.querySelector('svg[data-provider-icon="deepseek"]')).not.toBeNull();
    await user.click(deepseekQuickBtn);
    const dsDialog = screen.getByRole("dialog", { name: "添加服务商" });
    expect(within(dsDialog).getByRole("combobox", { name: "服务商" })).toHaveTextContent("DeepSeek");
    expect(within(dsDialog).getByLabelText("配置名称")).toHaveValue("DeepSeek");
    await user.click(within(dsDialog).getByRole("button", { name: "取消" }));
    unmount();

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
    expect(screen.queryByRole("region", { name: "模型测试" })).toBeNull();
    const zhipuTile = screen.getByRole("button", { name: "智谱" });
    expect(zhipuTile.querySelector('svg[data-provider-icon="zhipu"]')).not.toBeNull();
    await user.click(zhipuTile);
    const zpDialog = screen.getByRole("dialog", { name: "添加服务商" });
    expect(within(zpDialog).getByRole("combobox", { name: "服务商" })).toHaveTextContent("智谱");
    expect(within(zpDialog).getByRole("list", { name: "模型列表" })).toHaveTextContent("glm-5.4");
    await user.click(within(zpDialog).getByRole("button", { name: "取消" }));
  });

  it("零模型配置在测试区展示平静空态，卡片展示缺密钥标记与自定义主机摘要", () => {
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
          supportsModelListing: true,
          apiKeyConfigured: true,
          modelOverrides: {},
          resolvedModels: {},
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
          supportsModelListing: true,
          apiKeyConfigured: false,
          modelOverrides: {},
          resolvedModels: {},
        },
      ],
    };

    renderSettings({
      initialTab: "providers",
      runtimeStatus: emptyModelsStatus,
      aboutSlot: null,
    });

    const readyEmptyCard = screen.getByRole("article", { name: "DeepSeek 空模型有密钥" });
    expect(readyEmptyCard).not.toHaveTextContent("api.deepseek.com");
    const nokeyCard = screen.getByRole("article", { name: "自建网关空模型无密钥" });
    expect(nokeyCard).toHaveTextContent("empty-gw.example.com:8443");
    expect(within(nokeyCard).getByText("未配密钥")).toBeVisible();

    const testRegion = screen.getByRole("region", { name: "模型测试" });
    expect(within(testRegion).getByText("暂无可测试模型，请先为服务商同步或添加模型")).toBeVisible();
    expect(within(testRegion).getByRole("button", { name: "批量测试" })).toBeDisabled();
  });

  it("独立模型测试区支持多选有限并发批量测试、停止队列、重试失败与单处报错（无重复“连接失败”）", async () => {
    const user = userEvent.setup({ delay: null });
    const sixModels = Array.from({ length: 6 }, (_, i) => `claude-batch-${i + 1}`);
    const batchStatus: RuntimeStatusDto = {
      ...baseStatus,
      activeProfileId: "ant-batch",
      activeModel: "claude-batch-1",
      profiles: [
        {
          id: "ant-batch",
          name: "批量测试节点",
          preset: "anthropic",
          protocol: "anthropic_messages",
          baseUrl: "https://api.anthropic.com",
          maxOutputTokens: null,
          syncedModels: sixModels,
          customModels: [],
          supportsModelListing: true,
          apiKeyConfigured: true,
          modelOverrides: {},
          resolvedModels: {},
        },
      ],
    };

    const pendingProbes: Array<{
      model: string;
      resolve: (res: { model: string; latencyMs: number }) => void;
      reject: (err: unknown) => void;
    }> = [];
    const onTestModel = vi.fn(
      (input: { model: string }) =>
        new Promise<{ model: string; latencyMs: number }>((resolve, reject) => {
          pendingProbes.push({ model: input.model, resolve, reject });
        }),
    );

    renderSettings({
      initialTab: "providers",
      runtimeStatus: batchStatus,
      onTestModel,
      aboutSlot: null,
    });

    const testRegion = screen.getByRole("region", { name: "模型测试" });
    const batchBtn = within(testRegion).getByRole("button", { name: "批量测试" });
    expect(batchBtn).toBeDisabled();
    // 单服务商场景每行同样展示独立服务商标识。
    const singleProviderTags = testRegion.querySelectorAll('[data-provider-tag="ant-batch"]');
    expect(singleProviderTags).toHaveLength(6);
    expect(singleProviderTags[0]).toHaveTextContent("批量测试节点");

    // 1. 全选 6 个模型发起批量测试：并发池上限 4，前 4 个立即进入测试中、后 2 个进入排队中。
    await user.click(within(testRegion).getByRole("checkbox", { name: "全选当前列表模型" }));
    expect(within(testRegion).getByRole("button", { name: "批量测试 (6)" })).toBeEnabled();
    await user.click(within(testRegion).getByRole("button", { name: "批量测试 (6)" }));

    expect(pendingProbes).toHaveLength(4);
    expect(within(testRegion).getAllByText("测试中")).toHaveLength(4);
    expect(within(testRegion).getAllByText("排队中")).toHaveLength(2);
    expect(within(testRegion).getByRole("button", { name: "停止测试" })).toBeVisible();

    // 2. 第 1 个成功、第 2 个失败：自动推进第 5、6 个任务，且失败仅在行下 role=alert 单处显示（右侧仅中性“重试”，无“连接失败”）。
    await act(async () => {
      pendingProbes[0]?.resolve({ model: "claude-batch-1", latencyMs: 120 });
      pendingProbes[1]?.reject({
        code: "PROVIDER_ERROR",
        message: "模型 claude-batch-2 不可用（404）",
        retryable: false,
      });
      await Promise.resolve();
    });

    expect(await within(testRegion).findByText("已连通 · 120ms")).toBeVisible();
    const alerts = within(testRegion).getAllByRole("alert");
    expect(alerts).toHaveLength(1);
    expect(alerts[0]).toHaveTextContent("模型 claude-batch-2 不可用（404）");
    expect(within(testRegion).queryByText("连接失败")).toBeNull();
    expect(
      within(testRegion).getByRole("button", {
        name: "重试测试 批量测试节点 模型 claude-batch-2 连通性",
      }),
    ).toBeInTheDocument();
    expect(pendingProbes).toHaveLength(6);

    // 3. 点击“停止测试”：中止未完成项且保留已完成的 1 连通与 1 失败结果，迟到响应不得回写。
    await user.click(within(testRegion).getByRole("button", { name: "停止测试" }));
    expect(within(testRegion).queryByText("测试中")).toBeNull();
    expect(within(testRegion).queryByText("排队中")).toBeNull();
    expect(within(testRegion).getByText("已连通 · 120ms")).toBeVisible();
    expect(within(testRegion).getByRole("alert")).toHaveTextContent("模型 claude-batch-2 不可用（404）");

    await act(async () => {
      pendingProbes[2]?.resolve({ model: "claude-batch-3", latencyMs: 777 });
      await Promise.resolve();
    });
    expect(within(testRegion).queryByText("已连通 · 777ms")).toBeNull();

    // 4. 点击“重试失败 (1)”仅复测失败模型，成功后告警消失；点击“清空结果”与“清空选择”恢复初始态。
    await user.click(within(testRegion).getByRole("button", { name: "重试失败 (1)" }));
    expect(pendingProbes).toHaveLength(7);
    expect(pendingProbes[6]?.model).toBe("claude-batch-2");
    await act(async () => {
      pendingProbes[6]?.resolve({ model: "claude-batch-2", latencyMs: 145 });
      await Promise.resolve();
    });
    expect(await within(testRegion).findByText("已连通 · 145ms")).toBeVisible();
    expect(within(testRegion).queryByRole("alert")).toBeNull();

    await user.click(within(testRegion).getByRole("button", { name: "清空结果" }));
    expect(within(testRegion).queryByText("已连通 · 120ms")).toBeNull();
    await user.click(within(testRegion).getByRole("button", { name: "清空选择" }));
    expect(within(testRegion).getByRole("button", { name: "批量测试" })).toBeDisabled();
  });

  it("多服务商并发批量测试期间单方失效且请求挂起时，剩余服务商完成后立即释放批量运行态", async () => {
    const user = userEvent.setup({ delay: null });
    const pendingProbes: Array<{
      profileId?: string | null;
      model: string;
      resolve: (res: { model: string; latencyMs: number }) => void;
    }> = [];
    const onTestModel = vi.fn(
      (input: { profileId?: string | null; model: string }) =>
        new Promise<{ model: string; latencyMs: number }>((resolve) => {
          pendingProbes.push({
            ...(input.profileId !== undefined ? { profileId: input.profileId } : {}),
            model: input.model,
            resolve,
          });
        }),
    );

    renderSettings({
      initialTab: "providers",
      onTestModel,
      aboutSlot: null,
    });

    const testRegion = screen.getByRole("region", { name: "模型测试" });
    await user.click(
      within(testRegion).getByRole("checkbox", { name: "选择 Anthropic 官方 的 claude-sonnet-4-5" }),
    );
    await user.click(
      within(testRegion).getByRole("checkbox", { name: "选择 OpenAI Chat 网关 的 deepseek-chat" }),
    );
    await user.click(within(testRegion).getByRole("button", { name: "批量测试 (2)" }));

    expect(pendingProbes).toHaveLength(2);
    expect(within(testRegion).getByRole("button", { name: "停止测试" })).toBeVisible();

    // 在途期间清除 Anthropic 官方 密钥使其失效（其探测请求保持挂起未返回），因另一服务商仍在跑，batchRunning 保持 true。
    await user.click(screen.getByRole("button", { name: "编辑 Anthropic 官方" }));
    const editDialog = screen.getByRole("dialog", { name: "编辑服务商：Anthropic 官方" });
    await user.click(within(editDialog).getByRole("button", { name: "清除" }));
    await user.click(within(editDialog).getByRole("button", { name: "取消" }));
    expect(within(testRegion).getByRole("button", { name: "停止测试" })).toBeVisible();

    // 另一服务商完成后，即使失效服务商请求仍在挂起，也必须立刻退出 batchRunning 并恢复“批量测试”按钮。
    const chatGatewayProbe = pendingProbes.find((p) => p.profileId === "chat-gateway");
    const antProbe = pendingProbes.find((p) => p.profileId === "ant-main");
    await act(async () => {
      chatGatewayProbe?.resolve({ model: "deepseek-chat", latencyMs: 132 });
      await Promise.resolve();
    });
    expect(await within(testRegion).findByText("已连通 · 132ms")).toBeVisible();
    expect(within(testRegion).queryByRole("button", { name: "停止测试" })).toBeNull();
    expect(within(testRegion).getByRole("button", { name: "批量测试 (2)" })).toBeEnabled();

    // 失效方迟到响应仍被丢弃。
    await act(async () => {
      antProbe?.resolve({ model: "claude-sonnet-4-5", latencyMs: 999 });
      await Promise.resolve();
    });
    expect(within(testRegion).queryByText("已连通 · 999ms")).toBeNull();
  });

  it("测试区并发单测、同名模型同行标注，以及清除密钥/保存防乱序失效", async () => {
    const user = userEvent.setup({ delay: null });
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

    const testRegion = screen.getByRole("region", { name: "模型测试" });
    const dupTags = testRegion.querySelectorAll('[data-duplicate-model="true"]');
    expect(dupTags).toHaveLength(2);
    expect([...dupTags].map((el) => el.textContent)).toEqual(["Anthropic 官方", "Anthropic 公司中转"]);
    await user.click(
      within(testRegion).getByRole("button", {
        name: "测试 Anthropic 官方 模型 claude-sonnet-4-5 连通性",
      }),
    );
    await user.click(
      within(testRegion).getByRole("button", {
        name: "测试 Anthropic 官方 模型 claude-custom-preview 连通性",
      }),
    );
    expect(pendingProbes).toHaveLength(2);
    expect(within(testRegion).getAllByText("测试中")).toHaveLength(2);

    pendingProbes[0]?.resolve({ model: "claude-sonnet-4-5", latencyMs: 184 });
    expect(await within(testRegion).findByText("已连通 · 184ms")).toBeVisible();

    pendingProbes[1]?.reject({
      code: "PROVIDER_ERROR",
      message: "模型 claude-custom-preview 不存在（404）",
      retryable: false,
    });
    expect(await within(testRegion).findByRole("alert")).toHaveTextContent(
      "模型 claude-custom-preview 不存在（404）",
    );
    expect(within(testRegion).queryByText("连接失败")).toBeNull();

    // 探测在途期间清除密钥 -> 清空旧结果且丢弃迟到响应。
    await user.click(
      within(testRegion).getByRole("button", {
        name: /重新测试 Anthropic 官方 模型 claude-sonnet-4-5 连通性/,
      }),
    );
    expect(pendingProbes).toHaveLength(3);
    await user.click(screen.getByRole("button", { name: "编辑 Anthropic 官方" }));
    let editDialog = screen.getByRole("dialog", { name: "编辑服务商：Anthropic 官方" });
    await user.click(within(editDialog).getByRole("button", { name: "清除" }));
    await user.click(within(editDialog).getByRole("button", { name: "取消" }));
    expect(within(testRegion).queryByText("已连通 · 184ms")).toBeNull();
    expect(within(testRegion).queryByRole("alert")).toBeNull();
    expect(within(testRegion).queryByText("测试中")).toBeNull();

    await act(async () => {
      pendingProbes[2]?.resolve({ model: "claude-sonnet-4-5", latencyMs: 888 });
      await Promise.resolve();
    });
    expect(within(testRegion).queryByText("已连通 · 888ms")).toBeNull();

    // 探测在途期间编辑保存 -> 丢弃迟到响应。
    await user.click(
      within(testRegion).getByRole("button", {
        name: "测试 Anthropic 官方 模型 claude-sonnet-4-5 连通性",
      }),
    );
    await user.click(screen.getByRole("button", { name: "编辑 Anthropic 官方" }));
    editDialog = screen.getByRole("dialog", { name: "编辑服务商：Anthropic 官方" });
    await user.click(within(editDialog).getByRole("button", { name: "保存配置" }));
    await act(async () => {
      pendingProbes[3]?.resolve({ model: "claude-sonnet-4-5", latencyMs: 999 });
      await Promise.resolve();
    });
    expect(within(testRegion).queryByText("已连通 · 999ms")).toBeNull();
  });

  it("弹窗保存前连通测试：单处失败告警、改密钥 A->B->A 防复活及全连接参数变更失效", async () => {
    const user = userEvent.setup({ delay: null });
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

    await user.click(screen.getByRole("button", { name: "添加服务商" }));
    const newDialog = screen.getByRole("dialog", { name: "添加服务商" });
    await pickCustomSelectOption(user, "服务商", "智谱");
    const keyInput = within(newDialog).getByLabelText("API 密钥");
    await pasteInto(user, keyInput, "sk-zhipu-draft-1");
    await user.click(within(newDialog).getByRole("button", { name: "测试模型 glm-5.4 连通性" }));
    expect(pendingProbes[0]?.input).toEqual({
      preset: "zhipu",
      apiKey: "sk-zhipu-draft-1",
      model: "glm-5.4",
    });

    pendingProbes[0]?.reject({
      code: "PROVIDER_ERROR",
      message: "智谱 API Key 无效（401）",
      retryable: false,
    });
    expect(await within(newDialog).findByRole("alert")).toHaveTextContent("智谱 API Key 无效（401）");
    expect(within(newDialog).queryByText("连接失败")).toBeNull();

    await user.click(within(newDialog).getByRole("button", { name: "重试测试模型 glm-5.4 连通性" }));
    pendingProbes[1]?.resolve({ model: "glm-5.4", latencyMs: 215 });
    expect(await within(newDialog).findByText("已连通 · 215ms")).toBeVisible();

    // A -> B -> A 改密钥清空旧结果且不复活，在途探测修改密钥丢弃迟到响应。
    await pasteInto(user, keyInput, "2");
    expect(within(newDialog).queryByText("已连通 · 215ms")).toBeNull();
    await user.keyboard("{Backspace}");
    expect(keyInput).toHaveValue("sk-zhipu-draft-1");
    expect(within(newDialog).queryByText("已连通 · 215ms")).toBeNull();

    await user.click(within(newDialog).getByRole("button", { name: "测试模型 glm-5.4 连通性" }));
    await pasteInto(user, keyInput, "x");
    await user.keyboard("{Backspace}");
    expect(within(newDialog).queryByText("测试中")).toBeNull();
    await act(async () => {
      pendingProbes[2]?.resolve({ model: "glm-5.4", latencyMs: 777 });
      await Promise.resolve();
    });
    expect(within(newDialog).queryByText("已连通 · 777ms")).toBeNull();

    // 自定义服务商变更 authMode / baseUrl / protocol / preset 均清空探测结果并丢弃在途响应。
    await pickCustomSelectOption(user, "服务商", "自定义");
    await pasteInto(user, within(newDialog).getByLabelText("Base URL"), "https://probe-gw.example.com");
    await pasteInto(user, within(newDialog).getByLabelText("手动添加模型"), "custom-probe-model");
    await user.click(within(newDialog).getByRole("button", { name: "添加" }));

    await user.click(within(newDialog).getByRole("button", { name: "测试模型 custom-probe-model 连通性" }));
    pendingProbes.at(-1)?.resolve({ model: "custom-probe-model", latencyMs: 111 });
    expect(await within(newDialog).findByText("已连通 · 111ms")).toBeVisible();
    await user.click(within(newDialog).getByRole("button", { name: /高级选项/ }));
    await pickCustomSelectOption(user, "认证模式", "Bearer Token");
    expect(within(newDialog).queryByText("已连通 · 111ms")).toBeNull();

    await user.click(within(newDialog).getByRole("button", { name: "测试模型 custom-probe-model 连通性" }));
    pendingProbes.at(-1)?.resolve({ model: "custom-probe-model", latencyMs: 112 });
    expect(await within(newDialog).findByText("已连通 · 112ms")).toBeVisible();
    await pasteInto(user, within(newDialog).getByLabelText("Base URL"), "/v2");
    expect(within(newDialog).queryByText("已连通 · 112ms")).toBeNull();

    await user.click(within(newDialog).getByRole("button", { name: "测试模型 custom-probe-model 连通性" }));
    pendingProbes.at(-1)?.resolve({ model: "custom-probe-model", latencyMs: 113 });
    expect(await within(newDialog).findByText("已连通 · 113ms")).toBeVisible();
    await pickCustomSelectOption(user, "接口类型", "OpenAI Responses");
    expect(within(newDialog).queryByText("已连通 · 113ms")).toBeNull();

    await user.click(within(newDialog).getByRole("button", { name: "测试模型 custom-probe-model 连通性" }));
    const presetSwitchProbe = pendingProbes.at(-1);
    await pickCustomSelectOption(user, "服务商", "智谱");
    await pasteInto(user, within(newDialog).getByLabelText("手动添加模型"), "custom-probe-model");
    await user.click(within(newDialog).getByRole("button", { name: "添加" }));
    await act(async () => {
      presetSwitchProbe?.resolve({ model: "custom-probe-model", latencyMs: 114 });
      await Promise.resolve();
    });
    expect(within(newDialog).queryByText("已连通 · 114ms")).toBeNull();
  });

  it("多个同名服务商在模型测试区的筛选标签、同行徽标与主机名搜索均正确区分", async () => {
    const user = userEvent.setup({ delay: null });
    const relayBase = baseStatus.profiles[1];
    expect(relayBase).toBeDefined();
    if (!relayBase) return;

    const dupProviderStatus: RuntimeStatusDto = {
      ...baseStatus,
      activeProfileId: "gw-a",
      activeModel: "claude-sonnet-4-5",
      profiles: [
        {
          ...relayBase,
          id: "gw-a",
          name: "自用网关",
          baseUrl: "https://a.example.com",
          syncedModels: ["claude-sonnet-4-5"],
          apiKeyConfigured: true,
        },
        {
          ...relayBase,
          id: "gw-b",
          name: "自用网关",
          baseUrl: "https://b.example.com",
          syncedModels: ["claude-sonnet-4-5"],
          apiKeyConfigured: true,
        },
      ],
    };

    renderSettings({
      initialTab: "providers",
      runtimeStatus: dupProviderStatus,
      aboutSlot: null,
    });

    const testRegion = screen.getByRole("region", { name: "模型测试" });
    const filterGroup = within(testRegion).getByRole("group", { name: "按服务商筛选待测模型" });
    expect(
      within(filterGroup).getByRole("button", { name: /自用网关 · a\.example\.com/ }),
    ).toBeVisible();
    expect(
      within(filterGroup).getByRole("button", { name: /自用网关 · b\.example\.com/ }),
    ).toBeVisible();

    const dupTags = testRegion.querySelectorAll('[data-duplicate-model="true"]');
    expect([...dupTags].map((el) => el.textContent)).toEqual([
      "自用网关 · a.example.com",
      "自用网关 · b.example.com",
    ]);

    const search = within(testRegion).getByRole("searchbox", { name: "搜索待测模型" });
    await pasteInto(user, search, "a.example.com");
    expect(within(testRegion).getByText("1 / 2")).toBeVisible();
    expect(
      within(testRegion).getByRole("checkbox", {
        name: "选择 自用网关 · a.example.com 的 claude-sonnet-4-5",
      }),
    ).toBeVisible();
    expect(
      within(testRegion).queryByRole("checkbox", {
        name: "选择 自用网关 · b.example.com 的 claude-sonnet-4-5",
      }),
    ).toBeNull();
  });

  it("服务商卡片展示激活模型或单模型已解析展示名（仅不同时）、上下文上限来源与百万 Token 美元单价", () => {
    const richStatus: RuntimeStatusDto = {
      ...baseStatus,
      activeProfileId: "ant-main",
      activeModel: "claude-sonnet-4-5",
      profiles: baseStatus.profiles.map((p) => {
        if (p.id === "ant-main") {
          return {
            ...p,
            resolvedModels: {
              "claude-sonnet-4-5": {
                displayName: "Claude Sonnet 4.5",
                contextWindow: 1_000_000,
                contextWindowSource: "override",
                pricing: { inputPerMillion: 3, outputPerMillion: 15 },
                pricingSource: "catalog",
              },
            },
          };
        }
        if (p.id === "chat-gateway") {
          return {
            ...p,
            resolvedModels: {
              "deepseek-chat": {
                displayName: "deepseek-chat",
                contextWindow: 128_000,
                contextWindowSource: "catalog_inferred",
                pricing: { inputPerMillion: 0, outputPerMillion: 0 },
                pricingSource: "catalog_inferred",
              },
            },
          };
        }
        return p;
      }),
    };

    renderSettings({
      initialTab: "providers",
      runtimeStatus: richStatus,
      aboutSlot: null,
    });

    const antCard = screen.getByRole("article", { name: "Anthropic 官方" });
    expect(antCard).toHaveTextContent("Claude Sonnet 4.5");
    expect(antCard).toHaveTextContent("claude-sonnet-4-5");
    expect(antCard).toHaveTextContent("1M 覆写");
    expect(antCard).toHaveTextContent("$3 / $15");

    const gwCard = screen.getByRole("article", { name: "OpenAI Chat 网关" });
    expect(within(gwCard).getAllByText("deepseek-chat")).toHaveLength(1);
    expect(gwCard).toHaveTextContent("128k 推断");
    expect(gwCard).toHaveTextContent("$0");
  });
});
