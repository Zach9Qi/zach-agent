import { fireEvent, screen, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { describe, expect, it, vi } from "vitest";

import type { ProviderProfileDto, ReasoningEffort, RuntimeStatusDto, SetDefaultModelPolicyInput } from "@/types/ipc-provider";

import { SettingsView } from "./SettingsView";
import { baseStatus, buildSettingsProps, pasteInto, pickCustomSelectOption, renderSettings } from "./tests/settings-harness.test.helper";

const makeProfile = (overrides: Partial<ProviderProfileDto>): ProviderProfileDto => ({
  id: "p-1",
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
  ...overrides,
});

describe("DefaultModelAndReasoningGroup 默认模型与思考配置", () => {
  it("recent/manual 草稿拦截不发非法空载荷，切回 recent 退出草稿；搜索、同名消歧与 Escape/IME 防护正常", async () => {
    const user = userEvent.setup({ delay: null });
    const statusWithDupes: RuntimeStatusDto = {
      ...baseStatus,
      profiles: [
        makeProfile({
          id: "gw-a",
          name: "自用网关",
          baseUrl: "https://a.example.com",
          syncedModels: ["claude-sonnet-4-5", "gpt-5"],
        }),
        makeProfile({
          id: "gw-b",
          name: "自用网关",
          baseUrl: "https://b.example.com",
          syncedModels: ["claude-sonnet-4-5"],
          apiKeyConfigured: false,
        }),
      ],
    };

    const onSetDefaultModelPolicy = vi.fn(
      async (input: SetDefaultModelPolicyInput): Promise<RuntimeStatusDto> => ({
        ...statusWithDupes,
        defaultModelMode: input.mode,
        defaultModel: input.defaultModel,
      }),
    );

    renderSettings({
      initialTab: "providers",
      runtimeStatus: statusWithDupes,
      onSetDefaultModelPolicy,
      aboutSlot: null,
    });

    const group = screen.getByRole("group", { name: "默认模型与思考" });
    const modeGroup = within(group).getByRole("radiogroup", { name: "默认模型" });
    expect(within(modeGroup).getByRole("radio", { name: "最近使用" })).toHaveAttribute("aria-checked", "true");
    expect(within(group).queryByRole("combobox", { name: "指定模型" })).toBeNull();

    // recent -> manual：仅进入本地草稿，不向后端发送 { mode: "manual", defaultModel: null }
    await user.click(within(modeGroup).getByRole("radio", { name: "指定模型" }));
    expect(onSetDefaultModelPolicy).not.toHaveBeenCalled();
    const picker = within(group).getByRole("combobox", { name: "指定模型" });
    expect(picker).toHaveTextContent("请选择默认模型");

    // 选定前切回 recent 直接退出草稿，仍零 IPC 调用
    await user.click(within(modeGroup).getByRole("radio", { name: "最近使用" }));
    expect(onSetDefaultModelPolicy).not.toHaveBeenCalled();
    expect(within(group).queryByRole("combobox", { name: "指定模型" })).toBeNull();

    // 再次切回 manual 并打开可检索浮层：区分同名服务商主机与跨服务商同名模型
    await user.click(within(modeGroup).getByRole("radio", { name: "指定模型" }));
    await user.click(within(group).getByRole("combobox", { name: "指定模型" }));
    const listbox = screen.getByRole("listbox", { name: "可选默认模型" });
    // 同名服务商既在分组标题也在同名模型行内展示主机名消歧，不重复模型行（gpt-5）不再重复附带服务商名。
    expect(within(listbox).getAllByText("自用网关 · a.example.com")).toHaveLength(2);
    expect(within(listbox).getAllByText("自用网关 · b.example.com")).toHaveLength(2);
    expect(within(listbox).getByRole("option", { name: "gpt-5" })).toBeVisible();

    const searchInput = screen.getByRole("searchbox", { name: "搜索默认模型" });
    expect(searchInput).toHaveFocus();
    await pasteInto(user, searchInput, "b.example.com");
    expect(within(listbox).getAllByRole("option")).toHaveLength(1);
    expect(within(listbox).getByRole("option", { name: /claude-sonnet-4-5.*b\.example\.com/ })).toBeVisible();

    // IME 合成回车不误选；首按 Esc 清空搜索，再按 Esc 关闭弹层并回焦触发器
    fireEvent.keyDown(searchInput, { key: "Enter", isComposing: true });
    expect(onSetDefaultModelPolicy).not.toHaveBeenCalled();
    await user.keyboard("{Escape}");
    expect(searchInput).toHaveValue("");
    expect(screen.getByRole("listbox", { name: "可选默认模型" })).toBeInTheDocument();
    await user.keyboard("{Escape}");
    expect(screen.queryByRole("listbox", { name: "可选默认模型" })).toBeNull();
    expect(within(group).getByRole("combobox", { name: "指定模型" })).toHaveFocus();

    // 重新打开并选择模型 -> 提交 { mode: "manual", defaultModel }
    await user.click(within(group).getByRole("combobox", { name: "指定模型" }));
    const reopenedListbox = screen.getByRole("listbox", { name: "可选默认模型" });
    await user.click(
      within(reopenedListbox).getByRole("option", { name: /claude-sonnet-4-5.*b\.example\.com/ }),
    );
    expect(onSetDefaultModelPolicy).toHaveBeenCalledTimes(1);
    expect(onSetDefaultModelPolicy).toHaveBeenCalledWith({
      mode: "manual",
      defaultModel: { profileId: "gw-b", model: "claude-sonnet-4-5" },
    });
    expect(within(group).getByRole("combobox", { name: "指定模型" })).toHaveTextContent("claude-sonnet-4-5");

    // 已提交 manual 切回 recent 失败时回滚并内联报错，成功时更新为 recent
    onSetDefaultModelPolicy.mockRejectedValueOnce({ code: "STORAGE_ERROR", message: "写入配置失败", retryable: false });
    await user.click(within(modeGroup).getByRole("radio", { name: "最近使用" }));
    expect(await within(group.parentElement as HTMLElement).findByRole("alert")).toHaveTextContent("写入配置失败");
    expect(within(modeGroup).getByRole("radio", { name: "指定模型" })).toHaveAttribute("aria-checked", "true");

    await user.click(within(modeGroup).getByRole("radio", { name: "最近使用" }));
    expect(onSetDefaultModelPolicy).toHaveBeenLastCalledWith({ mode: "recent", defaultModel: null });
    expect(within(group).queryByRole("combobox", { name: "指定模型" })).toBeNull();
  });

  it("manual 失效提示、无模型禁用引导、默认思考等级即存与失败回滚、搜索定位", async () => {
    const user = userEvent.setup({ delay: null });
    const onSetDefaultReasoningEffort = vi
      .fn<(effort: ReasoningEffort | null) => Promise<RuntimeStatusDto>>()
      .mockResolvedValueOnce({ ...baseStatus, defaultReasoningEffort: null })
      .mockRejectedValueOnce({ code: "STORAGE_ERROR", message: "保存思考等级失败", retryable: false });

    const { rerender } = renderSettings({
      initialTab: "providers",
      runtimeStatus: {
        ...baseStatus,
        defaultModelMode: "manual",
        defaultModel: null,
        defaultReasoningEffort: "high",
      },
      onSetDefaultReasoningEffort,
      aboutSlot: null,
    });

    const group = screen.getByRole("group", { name: "默认模型与思考" });
    expect(within(group).getByRole("status")).toHaveTextContent("原指定的默认模型已失效，请重新指定");

    const effortCombo = within(group).getByRole("combobox", { name: "默认思考等级" });
    expect(effortCombo).toHaveTextContent("高");
    await user.click(effortCombo);
    const effortListbox = screen.getByRole("listbox");
    expect(within(effortListbox).getAllByRole("option").map((o) => o.textContent)).toEqual([
      "关闭",
      "低",
      "中",
      "高",
      "极高",
      "最大",
    ]);
    await user.click(within(effortListbox).getByRole("option", { name: "关闭" }));
    expect(onSetDefaultReasoningEffort).toHaveBeenCalledWith(null);
    expect(effortCombo).toHaveTextContent("关闭");

    // 失败回滚乐观值并显示 role="alert"
    await pickCustomSelectOption(user, "默认思考等级", "极高");
    expect(onSetDefaultReasoningEffort).toHaveBeenLastCalledWith("xhigh");
    expect(await screen.findByRole("alert")).toHaveTextContent("保存思考等级失败");
    expect(effortCombo).toHaveTextContent("关闭");

    // 无任何可选模型时指定模型触发器禁用并展示引导
    rerender(
      <SettingsView
        {...buildSettingsProps({
          initialTab: "providers",
          runtimeStatus: {
            ...baseStatus,
            defaultModelMode: "manual",
            defaultModel: null,
            profiles: [],
          },
          aboutSlot: null,
        }).props}
      />,
    );
    const emptyPicker = screen.getByRole("combobox", { name: "指定模型" });
    expect(emptyPicker).toBeDisabled();
    expect(emptyPicker).toHaveTextContent("暂无可选模型");

    // 在设置搜索框搜「默认模型」与「推理强度」均可保持模型广场与该分组可见
    const settingsSearch = screen.getByRole("searchbox", { name: "搜索设置" });
    await pasteInto(user, settingsSearch, "推理强度");
    expect(screen.getByRole("group", { name: "默认模型与思考" })).toBeVisible();
  });

  it("并发抢占返回 undefined 时回落真实 runtimeStatus；浮层清空按钮回车只清空且 Tab 离开收起", async () => {
    const user = userEvent.setup({ delay: null });
    const statusWithTwo: RuntimeStatusDto = {
      ...baseStatus,
      defaultModelMode: "manual",
      defaultModel: { profileId: "gw-a", model: "claude-sonnet-4-5" },
      defaultReasoningEffort: "high",
      profiles: [
        makeProfile({
          id: "gw-a",
          name: "自用网关",
          syncedModels: ["claude-sonnet-4-5", "gpt-5"],
        }),
      ],
    };
    const onSetDefaultModelPolicy = vi
      .fn<(input: SetDefaultModelPolicyInput) => Promise<RuntimeStatusDto | undefined>>()
      .mockResolvedValueOnce(undefined)
      .mockResolvedValueOnce(undefined);
    const onSetDefaultReasoningEffort = vi
      .fn<(effort: ReasoningEffort | null) => Promise<RuntimeStatusDto | undefined>>()
      .mockResolvedValueOnce(undefined);

    renderSettings({
      initialTab: "providers",
      runtimeStatus: statusWithTwo,
      onSetDefaultModelPolicy,
      onSetDefaultReasoningEffort,
      aboutSlot: null,
    });

    const group = screen.getByRole("group", { name: "默认模型与思考" });
    const modeGroup = within(group).getByRole("radiogroup", { name: "默认模型" });

    // 1. 思考等级与默认模型策略被 statusSeqRef 抢占丢弃（返回 undefined）时不覆盖本地态，回落原 runtimeStatus
    await pickCustomSelectOption(user, "默认思考等级", "最大");
    expect(onSetDefaultReasoningEffort).toHaveBeenCalledWith("max");
    expect(within(group).getByRole("combobox", { name: "默认思考等级" })).toHaveTextContent("高");

    await user.click(within(modeGroup).getByRole("radio", { name: "最近使用" }));
    expect(onSetDefaultModelPolicy).toHaveBeenCalledWith({ mode: "recent", defaultModel: null });
    expect(within(modeGroup).getByRole("radio", { name: "指定模型" })).toHaveAttribute("aria-checked", "true");

    await user.click(within(group).getByRole("combobox", { name: "指定模型" }));
    await user.click(within(screen.getByRole("listbox", { name: "可选默认模型" })).getByRole("option", { name: "gpt-5" }));
    expect(within(group).getByRole("combobox", { name: "指定模型" })).toHaveTextContent("claude-sonnet-4-5");

    // 2. 浮层搜索框清空按钮按 Enter 仅清空并保持打开、不误选；Tab 移出末按钮时关闭浮层
    await user.click(within(group).getByRole("combobox", { name: "指定模型" }));
    const searchInput = screen.getByRole("searchbox", { name: "搜索默认模型" });
    await pasteInto(user, searchInput, "gpt");
    const clearBtn = screen.getByRole("button", { name: "清空默认模型搜索" });
    await user.tab();
    expect(clearBtn).toHaveFocus();
    await user.keyboard("{Enter}");
    expect(searchInput).toHaveValue("");
    expect(screen.getByRole("listbox", { name: "可选默认模型" })).toBeInTheDocument();
    expect(onSetDefaultModelPolicy).toHaveBeenCalledTimes(2);

    await user.tab();
    expect(screen.queryByRole("listbox", { name: "可选默认模型" })).toBeNull();
  });
});
