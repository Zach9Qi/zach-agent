import { fireEvent, render, screen, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { describe, expect, it, vi } from "vitest";

import type { ReasoningEffort, RuntimeStatusDto } from "@/types/ipc-provider";

import { ChatWorkspace } from "./ChatWorkspace";
import { EMPTY_COMPOSER_DRAFT } from "./composer/slash-commands";
import { readyStatus, renderWorkspace } from "./tests/chat-workspace-fixtures.test.helper";

async function pasteText(
  user: ReturnType<typeof userEvent.setup>,
  el: HTMLElement,
  value: string,
) {
  await user.click(el);
  await user.paste(value);
}

describe("ChatWorkspace ModelSwitcher 分栏切换、搜索与思考档位", () => {
  it("ModelSwitcher 左右分栏切换服务商与模型、捕获阶段 Escape 不误伤停止生成、支持直达设置与预览提示", async () => {
    const user = userEvent.setup({ delay: null });
    const onSelectActiveModel = vi.fn().mockResolvedValue(undefined);
    const onOpenSettings = vi.fn();
    const onStop = vi.fn();

    const { rerender } = renderWorkspace({
      isStreaming: true,
      onSelectActiveModel,
      onOpenSettings,
      onStop,
    });

    const trigger = screen.getByRole("button", { name: "模型配置：claude-sonnet-4-5" });
    expect(trigger.querySelector('svg[data-provider-icon="anthropic"]')).not.toBeNull();
    await user.click(trigger);

    const dialog = screen.getByRole("dialog", { name: "切换模型" });
    const nav = within(dialog).getByRole("navigation", { name: "模型分类与服务商" });
    expect(nav).toHaveTextContent("Anthropic 官方");
    expect(nav.querySelector('svg[data-provider-icon="anthropic"]')).not.toBeNull();
    expect(nav).toHaveTextContent("OpenAI Chat 网关");
    // 左侧服务商列表仅展示图标、名称与计数，不展示多余协议标签。
    expect(nav).not.toHaveTextContent("OpenAI Chat 网关 · OpenAI Chat");
    expect(nav.querySelector('svg[data-provider-icon="custom"]')).not.toBeNull();

    // 置顶顺序：收藏在最上方，最近使用紧邻收藏下方。
    const favTab = within(nav).getByRole("button", { name: /^收藏/ });
    const recentTab = within(nav).getByRole("button", { name: /^最近使用/ });
    expect(favTab.compareDocumentPosition(recentTab) & Node.DOCUMENT_POSITION_FOLLOWING).toBeTruthy();

    // 流式生成期间打开浮层按 Escape 仅关闭浮层，不误触 onStop。
    fireEvent.keyDown(window, { key: "Escape" });
    expect(screen.queryByRole("dialog", { name: "切换模型" })).toBeNull();
    expect(onStop).not.toHaveBeenCalled();

    // 重新打开：默认选中当前激活服务商，切到左侧另一个服务商并查看右侧未配密钥提示与模型。
    await user.click(trigger);
    const reopenedDialog = screen.getByRole("dialog", { name: "切换模型" });
    const reopenedNav = within(reopenedDialog).getByRole("navigation", {
      name: "模型分类与服务商",
    });
    const antTab = within(reopenedNav).getByRole("button", { name: /Anthropic 官方/ });
    const relayTab = within(reopenedNav).getByRole("button", { name: /OpenAI Chat 网关/ });
    expect(antTab).toHaveAttribute("aria-pressed", "true");
    expect(relayTab).toHaveAttribute("aria-pressed", "false");
    expect(within(reopenedDialog).queryByRole("button", { name: "deepseek-chat" })).toBeNull();
    await user.click(relayTab);
    expect(relayTab).toHaveAttribute("aria-pressed", "true");
    expect(within(reopenedDialog).getByText("未配密钥")).toBeInTheDocument();
    await user.click(within(reopenedDialog).getByRole("button", { name: "deepseek-chat" }));
    expect(onSelectActiveModel).toHaveBeenCalledWith("chat-relay", "deepseek-chat");
    expect(screen.queryByRole("dialog", { name: "切换模型" })).toBeNull();

    // 点击顶栏轻图标入口直达设置页“模型广场”Tab。
    await user.click(trigger);
    await user.click(screen.getByRole("button", { name: "前往模型广场" }));
    expect(onOpenSettings).toHaveBeenCalledWith("providers");

    // 浏览器预览模式提示仅桌面端可用。
    rerender(
      <ChatWorkspace
        isDesktop={false}
        onOpenSettings={onOpenSettings}
        runtime={{
          status: null,
          loading: false,
          error: null,
        }}
        conversation={{
          messages: [],
          draft: EMPTY_COMPOSER_DRAFT,
          isStreaming: false,
          error: null,
          onDraftChange: vi.fn(),
          onSend: vi.fn(),
          onStop: vi.fn(),
        }}
      />,
    );
    await user.click(screen.getByRole("button", { name: "模型配置：模型（预览）" }));
    expect(screen.getByRole("dialog", { name: "切换模型" })).toHaveTextContent(
      "当前为浏览器预览模式，切换模型与同步配置仅在桌面应用中可用",
    );
  });


  it("ModelSwitcher 全局思考开关与跨协议通用档位保活浮层、记忆上次档位、失败回退且 Esc 不触发停止生成", async () => {
    const user = userEvent.setup({ delay: null });
    let currentStatus: RuntimeStatusDto = structuredClone(readyStatus);
    const onSelectActiveModel = vi.fn().mockResolvedValue(undefined);
    const onStop = vi.fn();
    let failNext = false;

    const rerenderHolder: { current: ((ui: React.ReactElement) => void) | null } = {
      current: null,
    };
    const onSetReasoningEffort = vi.fn(async (effort: ReasoningEffort | null) => {
      if (failNext) {
        failNext = false;
        throw {
          code: "INVALID_INPUT",
          message: "写入推理强度失败",
          retryable: false,
        };
      }
      currentStatus = {
        ...currentStatus,
        reasoningEffort: effort,
      };
      rerenderHolder.current?.(
        <ChatWorkspace
          isDesktop
          onOpenSettings={vi.fn()}
          runtime={{
            status: currentStatus,
            loading: false,
            error: null,
            onSelectModel: onSelectActiveModel,
            onSetReasoningEffort,
          }}
          conversation={{
            messages: [],
            draft: EMPTY_COMPOSER_DRAFT,
            isStreaming: true,
            error: null,
            onDraftChange: vi.fn(),
            onSend: vi.fn(),
            onStop,
          }}
        />,
      );
    });

    const rendered = render(
      <ChatWorkspace
        isDesktop
        onOpenSettings={vi.fn()}
        runtime={{
          status: currentStatus,
          loading: false,
          error: null,
          onSelectModel: onSelectActiveModel,
          onSetReasoningEffort,
        }}
        conversation={{
          messages: [],
          draft: EMPTY_COMPOSER_DRAFT,
          isStreaming: true,
          error: null,
          onDraftChange: vi.fn(),
          onSend: vi.fn(),
          onStop,
        }}
      />,
    );
    rerenderHolder.current = rendered.rerender;

    // 默认思考开关关闭：无逐模型推理强度按钮，也不显示档位分段控件。
    await user.click(screen.getByRole("button", { name: "模型配置：claude-sonnet-4-5" }));
    const dialog = screen.getByRole("dialog", { name: "切换模型" });
    expect(within(dialog).queryByRole("button", { name: /设置 .* 推理强度/ })).toBeNull();
    const thinkingSwitch = within(dialog).getByRole("switch", { name: "思考" });
    expect(thinkingSwitch).toHaveAttribute("aria-checked", "false");
    expect(within(dialog).queryByRole("radiogroup", { name: "思考强度" })).toBeNull();

    // 打开全局思考开关：默认切至“中”，展开跨协议 5 档（低/中/高/极高/最高），浮层保持打开且不切换激活模型。
    await user.click(thinkingSwitch);
    expect(onSetReasoningEffort).toHaveBeenCalledWith("medium");
    expect(onSelectActiveModel).not.toHaveBeenCalled();
    expect(screen.getByRole("dialog", { name: "切换模型" })).toBeInTheDocument();
    const effortGroup = within(dialog).getByRole("radiogroup", { name: "思考强度" });
    expect(
      within(effortGroup)
        .getAllByRole("radio")
        .map((node) => node.textContent),
    ).toEqual(["低", "中", "高", "极高", "最高"]);
    expect(within(effortGroup).getByRole("radio", { name: "中" })).toHaveAttribute(
      "aria-checked",
      "true",
    );
    expect(screen.getByRole("button", { name: "模型配置：claude-sonnet-4-5 · 中" })).toBeVisible();

    // 切换为“高”并验证失败回退与就地告警。
    await user.click(within(effortGroup).getByRole("radio", { name: "高" }));
    expect(onSetReasoningEffort).toHaveBeenLastCalledWith("high");
    expect(within(effortGroup).getByRole("radio", { name: "高" })).toHaveAttribute(
      "aria-checked",
      "true",
    );
    expect(screen.getByRole("button", { name: "模型配置：claude-sonnet-4-5 · 高" })).toBeVisible();

    failNext = true;
    await user.click(within(effortGroup).getByRole("radio", { name: "极高" }));
    expect(await within(dialog).findByRole("alert")).toHaveTextContent("写入推理强度失败");
    expect(within(effortGroup).getByRole("radio", { name: "高" })).toHaveAttribute(
      "aria-checked",
      "true",
    );
    expect(within(effortGroup).getByRole("radio", { name: "极高" })).toHaveAttribute(
      "aria-checked",
      "false",
    );

    // 关闭开关清空为 null 并隐藏档位；再重新打开自动恢复上次选中的“高”。
    await user.click(thinkingSwitch);
    expect(onSetReasoningEffort).toHaveBeenLastCalledWith(null);
    expect(within(dialog).queryByRole("radiogroup", { name: "思考强度" })).toBeNull();
    expect(screen.getByRole("button", { name: "模型配置：claude-sonnet-4-5" })).toBeVisible();

    await user.click(thinkingSwitch);
    expect(onSetReasoningEffort).toHaveBeenLastCalledWith("high");
    expect(
      within(within(dialog).getByRole("radiogroup", { name: "思考强度" })).getByRole("radio", {
        name: "高",
      }),
    ).toHaveAttribute("aria-checked", "true");

    // 按 Escape 关闭整个浮层且不误触停止生成。
    await user.keyboard("{Escape}");
    expect(screen.queryByRole("dialog", { name: "切换模型" })).toBeNull();
    expect(onStop).not.toHaveBeenCalled();
  });

  it("冷启动已持久化思考档位时关闭开关再重新开启仍恢复原档位", async () => {
    const user = userEvent.setup({ delay: null });
    let currentStatus: RuntimeStatusDto = {
      ...structuredClone(readyStatus),
      reasoningEffort: "xhigh",
    };
    const rerenderHolder: { current: ((ui: React.ReactElement) => void) | null } = {
      current: null,
    };
    const onSetReasoningEffort = vi.fn(async (effort: ReasoningEffort | null) => {
      currentStatus = {
        ...currentStatus,
        reasoningEffort: effort,
      };
      rerenderHolder.current?.(
        <ChatWorkspace
          isDesktop
          onOpenSettings={vi.fn()}
          runtime={{
            status: currentStatus,
            loading: false,
            error: null,
            onSelectModel: vi.fn().mockResolvedValue(undefined),
            onSetReasoningEffort,
          }}
          conversation={{
            messages: [],
            draft: EMPTY_COMPOSER_DRAFT,
            isStreaming: false,
            error: null,
            onDraftChange: vi.fn(),
            onSend: vi.fn(),
            onStop: vi.fn(),
          }}
        />,
      );
    });

    const rendered = render(
      <ChatWorkspace
        isDesktop
        onOpenSettings={vi.fn()}
        runtime={{
          status: currentStatus,
          loading: false,
          error: null,
          onSelectModel: vi.fn().mockResolvedValue(undefined),
          onSetReasoningEffort,
        }}
        conversation={{
          messages: [],
          draft: EMPTY_COMPOSER_DRAFT,
          isStreaming: false,
          error: null,
          onDraftChange: vi.fn(),
          onSend: vi.fn(),
          onStop: vi.fn(),
        }}
      />,
    );
    rerenderHolder.current = rendered.rerender;

    await user.click(screen.getByRole("button", { name: "模型配置：claude-sonnet-4-5 · 极高" }));
    const dialog = screen.getByRole("dialog", { name: "切换模型" });
    const thinkingSwitch = within(dialog).getByRole("switch", { name: "思考" });
    expect(thinkingSwitch).toHaveAttribute("aria-checked", "true");

    // 未点选过任何具体档位：先关为 null，再开启应恢复冷启动持久化档位 "xhigh" 而非默认 "medium"。
    await user.click(thinkingSwitch);
    expect(onSetReasoningEffort).toHaveBeenLastCalledWith(null);
    await user.click(thinkingSwitch);
    expect(onSetReasoningEffort).toHaveBeenLastCalledWith("xhigh");
  });

  it("ModelSwitcher 支持左右栏独立搜索、收藏回滚与取消末项自动清筛", async () => {
    const user = userEvent.setup({ delay: null });
    let currentStatus: RuntimeStatusDto = structuredClone(readyStatus);
    const onSelectActiveModel = vi.fn().mockResolvedValue(undefined);
    let failNextFavorite = false;

    const rerenderHolder: { current: ((ui: React.ReactElement) => void) | null } = {
      current: null,
    };
    const onSetModelFavorite = vi.fn(
      async (profileId: string, model: string, favorite: boolean) => {
        if (failNextFavorite) {
          failNextFavorite = false;
          throw { code: "INVALID_INPUT", message: "写入收藏状态失败", retryable: false };
        }
        currentStatus = {
          ...currentStatus,
          favoriteModels: favorite
            ? [...currentStatus.favoriteModels, { profileId, model }]
            : currentStatus.favoriteModels.filter(
                (item) => !(item.profileId === profileId && item.model === model),
              ),
        };
        rerenderHolder.current?.(
          <ChatWorkspace
            isDesktop
            onOpenSettings={vi.fn()}
            runtime={{
              status: currentStatus,
              loading: false,
              error: null,
              onSelectModel: onSelectActiveModel,
              onSetModelFavorite,
            }}
            conversation={{
              messages: [],
              draft: EMPTY_COMPOSER_DRAFT,
              isStreaming: true,
              error: null,
              onDraftChange: vi.fn(),
              onSend: vi.fn(),
              onStop: vi.fn(),
            }}
          />,
        );
      },
    );

    const rendered = render(
      <ChatWorkspace
        isDesktop
        onOpenSettings={vi.fn()}
        runtime={{
          status: currentStatus,
          loading: false,
          error: null,
          onSelectModel: onSelectActiveModel,
          onSetModelFavorite,
        }}
        conversation={{
          messages: [],
          draft: EMPTY_COMPOSER_DRAFT,
          isStreaming: true,
          error: null,
          onDraftChange: vi.fn(),
          onSend: vi.fn(),
          onStop: vi.fn(),
        }}
      />,
    );
    rerenderHolder.current = rendered.rerender;

    await user.click(screen.getByRole("button", { name: "模型配置：claude-sonnet-4-5" }));
    const dialog = screen.getByRole("dialog", { name: "切换模型" });
    const globalSearch = within(dialog).getByRole("searchbox", { name: "全局搜索所有模型" });
    const providerSearch = within(dialog).getByRole("searchbox", { name: "搜索服务商" });
    const localSearch = within(dialog).getByRole("searchbox", { name: "搜索当前列表模型" });
    expect(globalSearch).toHaveFocus();

    // 左侧独立筛选服务商并按 Escape 先清空左侧搜索词。
    await pasteText(user, providerSearch, "网关");
    const nav = within(dialog).getByRole("navigation", { name: "模型分类与服务商" });
    expect(within(nav).getByRole("button", { name: /^收藏/ })).toBeVisible();
    expect(within(nav).getByRole("button", { name: /OpenAI Chat 网关/ })).toBeVisible();
    expect(within(nav).queryByRole("button", { name: /Anthropic 官方/ })).toBeNull();
    await user.keyboard("{Escape}");
    expect(providerSearch).toHaveValue("");
    expect(within(nav).getByRole("button", { name: /Anthropic 官方/ })).toBeVisible();

    // 右侧局部筛选 + 收藏切换与失败回滚。
    await pasteText(user, localSearch, "opus");
    expect(within(dialog).getByRole("button", { name: "claude-opus-4-1" })).toBeVisible();
    expect(within(dialog).queryByRole("button", { name: "claude-sonnet-4-5" })).toBeNull();
    await user.click(within(dialog).getByRole("button", { name: "收藏 claude-opus-4-1" }));
    expect(onSetModelFavorite).toHaveBeenCalledWith("ant-main", "claude-opus-4-1", true);

    failNextFavorite = true;
    await user.click(within(dialog).getByRole("button", { name: "取消收藏 claude-opus-4-1" }));
    expect(await within(dialog).findByRole("alert")).toHaveTextContent("写入收藏状态失败");
    expect(within(dialog).getByRole("button", { name: "取消收藏 claude-opus-4-1" })).toHaveAttribute(
      "aria-pressed",
      "true",
    );

    // 收藏标签筛选期取消最后一个收藏：自动清空局部搜索且不显示 0/0，再经全局搜索重新收藏不残留旧词。
    await user.click(within(nav).getByRole("button", { name: /^收藏/ }));
    const favLocalSearch = within(dialog).getByRole("searchbox", { name: "搜索当前列表模型" });
    await pasteText(user, favLocalSearch, "opus");
    expect(within(dialog).getByText("1/1")).toBeVisible();
    await user.click(within(dialog).getByRole("button", { name: "取消收藏 claude-opus-4-1" }));
    expect(within(dialog).getByText("暂无收藏模型")).toBeVisible();
    expect(favLocalSearch).toBeDisabled();
    expect(favLocalSearch).toHaveValue("");
    expect(within(dialog).queryByText("0/0")).toBeNull();

    await pasteText(user, globalSearch, "deepseek");
    await user.click(within(dialog).getByRole("button", { name: "收藏 deepseek-chat" }));
    await user.clear(globalSearch);
    expect(within(dialog).getByRole("button", { name: /deepseek-chat.*OpenAI Chat 网关/ })).toBeVisible();
  });

  it("ModelSwitcher 支持最近使用标签、全局搜索清空与 Escape 分层回焦", async () => {
    const user = userEvent.setup({ delay: null });
    const onStop = vi.fn();
    renderWorkspace({
      isStreaming: true,
      onStop,
      runtimeStatus: {
        ...structuredClone(readyStatus),
        recentModels: [
          { profileId: "chat-relay", model: "deepseek-chat" },
          { profileId: "ant-main", model: "claude-sonnet-4-5" },
        ],
      },
    });

    const trigger = screen.getByRole("button", { name: "模型配置：claude-sonnet-4-5" });
    await user.click(trigger);
    const dialog = screen.getByRole("dialog", { name: "切换模型" });
    const nav = within(dialog).getByRole("navigation", { name: "模型分类与服务商" });
    await user.click(within(nav).getByRole("button", { name: /^最近使用/ }));
    const recentButtons = within(dialog)
      .getAllByRole("button")
      .filter((btn) => /deepseek-chat|claude-sonnet-4-5/.test(btn.textContent ?? ""));
    expect(recentButtons[0]).toHaveTextContent("deepseek-chat");
    expect(recentButtons[0]).toHaveTextContent("OpenAI Chat 网关");

    const globalSearch = within(dialog).getByRole("searchbox", { name: "全局搜索所有模型" });
    await pasteText(user, globalSearch, "deepseek");
    expect(within(dialog).getByText("全局搜索结果")).toBeVisible();
    expect(within(dialog).getByRole("button", { name: "deepseek-chat" })).toBeVisible();

    await user.clear(globalSearch);
    await pasteText(user, globalSearch, "no-such-model");
    expect(within(dialog).getByText("未找到匹配“no-such-model”的模型")).toBeVisible();
    await user.click(within(dialog).getByRole("button", { name: "清空筛选" }));
    expect(globalSearch).toHaveValue("");
    expect(within(dialog).getByRole("navigation", { name: "模型分类与服务商" })).toBeVisible();

    await pasteText(user, globalSearch, "opus");
    await user.keyboard("{Escape}");
    expect(globalSearch).toHaveValue("");
    expect(screen.getByRole("dialog", { name: "切换模型" })).toBeInTheDocument();
    expect(onStop).not.toHaveBeenCalled();

    await user.keyboard("{Escape}");
    expect(screen.queryByRole("dialog", { name: "切换模型" })).toBeNull();
    expect(trigger).toHaveFocus();
    expect(onStop).not.toHaveBeenCalled();
  });

  it("非空草稿且空闲时在 ModelSwitcher 搜索框按 Enter 不误触发消息发送", async () => {
    const user = userEvent.setup({ delay: null });
    const onSend = vi.fn();

    renderWorkspace({
      draft: "帮我检查这段代码",
      isStreaming: false,
      onSend,
    });

    await user.click(screen.getByRole("button", { name: "模型配置：claude-sonnet-4-5" }));
    const dialog = screen.getByRole("dialog", { name: "切换模型" });
    const globalSearch = within(dialog).getByRole("searchbox", { name: "全局搜索所有模型" });
    await pasteText(user, globalSearch, "deepseek");
    await user.keyboard("{Enter}");

    expect(onSend).not.toHaveBeenCalled();
    expect(screen.getByRole("dialog", { name: "切换模型" })).toBeInTheDocument();
    expect(within(dialog).getByRole("button", { name: "deepseek-chat" })).toBeVisible();
  });

  it("零服务商配置时 ModelSwitcher 显示未配置模型空态并支持点击前往模型广场", async () => {
    const user = userEvent.setup({ delay: null });
    const onOpenSettings = vi.fn();

    renderWorkspace({
      runtimeStatus: {
        ...readyStatus,
        activeProfileId: null,
        activeModel: null,
        profiles: [],
      },
      onOpenSettings,
    });

    const trigger = screen.getByRole("button", { name: "模型配置：未配置模型" });
    expect(trigger).toBeVisible();
    await user.click(trigger);

    const dialog = screen.getByRole("dialog", { name: "切换模型" });
    expect(within(dialog).getByText("尚未添加服务商，请前往模型广场配置。")).toBeVisible();
    await user.click(within(dialog).getByRole("button", { name: "前往模型广场" }));
    expect(onOpenSettings).toHaveBeenCalledWith("providers");
    expect(screen.queryByRole("dialog", { name: "切换模型" })).toBeNull();
  });

  it("ModelSwitcher 行内统一仅展示上下文上限（价格收进悬浮提示），且不改变按钮可访问名称与单行点击选择", async () => {
    const user = userEvent.setup({ delay: null });
    const onSelectActiveModel = vi.fn().mockResolvedValue(undefined);
    const statusWithMeta: RuntimeStatusDto = {
      ...structuredClone(readyStatus),
      favoriteModels: [{ profileId: "chat-relay", model: "deepseek-chat" }],
      profiles: readyStatus.profiles.map((p) =>
        p.id === "ant-main"
          ? {
              ...p,
              resolvedModels: {
                "claude-sonnet-4-5": {
                  displayName: "Claude Sonnet 4.5",
                  contextWindow: 1_000_000,
                  pricing: { inputPerMillion: 3, outputPerMillion: 15 },
                },
                "claude-opus-4-1": {
                  contextWindow: 200_000,
                },
              },
            }
          : {
              ...p,
              resolvedModels: {
                "deepseek-chat": {
                  displayName: "DeepSeek Free",
                  contextWindow: 128_000,
                  pricing: { inputPerMillion: 0, outputPerMillion: 0 },
                },
              },
            },
      ),
    };

    renderWorkspace({
      runtimeStatus: statusWithMeta,
      onSelectActiveModel,
    });

    await user.click(screen.getByRole("button", { name: "模型配置：claude-sonnet-4-5" }));
    const dialog = screen.getByRole("dialog", { name: "切换模型" });

    // 行内统一仅展示紧凑上下文上限，不拼接美元单价；单价保留于悬停提示中。
    const sonnetBtn = within(dialog).getByRole("button", { name: "claude-sonnet-4-5" });
    expect(sonnetBtn).toHaveTextContent("1M");
    expect(sonnetBtn).not.toHaveTextContent("$");
    expect(sonnetBtn).toHaveAccessibleDescription("1M");
    expect(sonnetBtn).toHaveAttribute("title", expect.stringContaining("输入 $3 / 输出 $15"));

    const opusBtn = within(dialog).getByRole("button", { name: "claude-opus-4-1" });
    expect(opusBtn).toHaveTextContent("200k");
    expect(opusBtn).not.toHaveTextContent("$");

    // 收藏页签同样仅展示上下文上限且可按 displayName 检索。
    await user.click(
      within(within(dialog).getByRole("navigation", { name: "模型分类与服务商" })).getByRole(
        "button",
        { name: /^收藏/ },
      ),
    );
    const favBtn = within(dialog).getByRole("button", { name: /deepseek-chat.*OpenAI Chat 网关/ });
    expect(favBtn).toHaveTextContent("128k");
    expect(favBtn).not.toHaveTextContent("$");
    await pasteText(
      user,
      within(dialog).getByRole("searchbox", { name: "搜索当前列表模型" }),
      "DeepSeek Free",
    );
    expect(within(dialog).getByRole("button", { name: /deepseek-chat.*OpenAI Chat 网关/ })).toBeVisible();

    await user.click(favBtn);
    expect(onSelectActiveModel).toHaveBeenCalledWith("chat-relay", "deepseek-chat");
  });
});
