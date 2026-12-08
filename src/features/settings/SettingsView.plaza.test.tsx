import { act, screen, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { describe, expect, it, vi } from "vitest";

import type { RuntimeStatusDto, SaveProviderProfileInput } from "@/types/ipc-provider";

import type { RefreshProviderModelsOutcome } from "./provider-profile-draft";
import {
  OPENAI_EFFORTS,
  baseStatus,
  buildSavedStatus,
  pasteInto,
  pickCustomSelectOption,
  renderSettings,
} from "./tests/settings-harness.test.helper";

describe("SettingsView 模型广场、按需同步与模型实际连通测试", () => {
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
    expect(screen.getByText("Anthropic 官方")).toBeVisible();

    // 6. 过期刷新返回 { status: "stale" } 时不覆盖页面反馈。
    onRefreshModels.mockResolvedValueOnce({ status: "stale" });
    await user.click(screen.getByRole("button", { name: "编辑 Anthropic 官方" }));
    dialog = screen.getByRole("dialog", { name: "编辑服务商：Anthropic 官方" });
    await pasteInto(user, within(dialog).getByLabelText("API 密钥"), "sk-ant-stale-check");
    await user.click(within(dialog).getByRole("button", { name: "保存配置" }));
    expect(screen.queryByRole("alert")).toBeNull();
    expect(screen.getByRole("status")).toHaveTextContent("配置已保存，正在同步模型…");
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
    await pasteInto(user, modelSearch, "model-18");
    expect(within(orCard).getByText("1 / 19")).toBeVisible();
    expect(within(modelList).getByText("openrouter-model-18")).toBeVisible();
    expect(within(modelList).queryByText("openrouter-model-1")).toBeNull();

    await user.clear(modelSearch);
    await pasteInto(user, modelSearch, "no-such-model");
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
    await pasteInto(user, keyInput, "sk-zhipu-draft-1");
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

    await pasteInto(user, keyInput, "2");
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
    await pasteInto(user, within(newDialog).getByLabelText("Base URL"), "https://probe-gw.example.com");
    await pasteInto(user, within(newDialog).getByLabelText("手动添加模型"), "custom-probe-model");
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
    await pasteInto(user, within(newDialog).getByLabelText("Base URL"), "/v2");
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
    await pasteInto(user, within(newDialog).getByLabelText("手动添加模型"), "custom-probe-model");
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
