import { cleanup, render, screen, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { afterEach, describe, expect, it, vi } from "vitest";

import type { PresetSummaryDto } from "@/types/ipc-prompts";

import { ChatWorkspace } from "../ChatWorkspace";
import { readyStatus } from "../tests/chat-workspace-fixtures.test.helper";
import { EMPTY_COMPOSER_DRAFT } from "./slash-commands";
import { PresetSwitcher } from "./PresetSwitcher";

afterEach(cleanup);

const PRESETS: PresetSummaryDto[] = [
  {
    id: "code-assistant",
    name: "编程助手",
    description: "负责日常代码修改、重构与排查",
    scope: "builtin",
    readonly: true,
    defaultApprovalMode: "auto_edit",
  },
  {
    id: "architect-review",
    name: "架构审校",
    description: "聚焦跨模块边界检查与风险梳理",
    scope: "global",
    readonly: false,
  },
];

describe("PresetSwitcher 输入舱预设胶囊与浮层", () => {
  it("展示「通用」与内置/自定义预设，支持点击选中关闭、键盘导航与 Escape 归还焦点", async () => {
    const user = userEvent.setup({ delay: null });
    const onSelectPreset = vi.fn().mockResolvedValue(true);

    const { rerender } = render(
      <PresetSwitcher
        isDesktop
        presetId={null}
        presets={PRESETS}
        onSelectPreset={onSelectPreset}
      />,
    );

    const trigger = screen.getByRole("button", { name: "角色预设：通用" });
    await user.click(trigger);

    const dialog = screen.getByRole("dialog", { name: "角色预设" });
    const radiogroup = within(dialog).getByRole("radiogroup", { name: "角色预设选项" });
    const radios = within(radiogroup).getAllByRole("radio");
    expect(radios).toHaveLength(3);
    expect(radios[0]).toHaveTextContent("通用");
    expect(radios[0]).toHaveAttribute("aria-checked", "true");
    expect(radios[1]).toHaveTextContent("编程助手");
    expect(radios[1]).toHaveTextContent("内置");
    expect(radios[2]).toHaveTextContent("架构审校");
    expect(radios[2]).toHaveTextContent("自定义");

    // 键盘方向键在单选组内切换焦点，Escape 关闭并归还焦点到触发胶囊
    radios[0]?.focus();
    await user.keyboard("{ArrowDown}");
    expect(document.activeElement).toBe(radios[1]);
    await user.keyboard("{Escape}");
    expect(screen.queryByRole("dialog", { name: "角色预设" })).toBeNull();
    expect(document.activeElement).toBe(trigger);

    // 再次打开并选择编程助手
    await user.click(trigger);
    await user.click(screen.getByRole("radio", { name: /编程助手/ }));
    expect(onSelectPreset).toHaveBeenCalledWith("code-assistant");
    expect(screen.queryByRole("dialog", { name: "角色预设" })).toBeNull();

    // 外部更新选中 presetId 后胶囊文案随动
    rerender(
      <PresetSwitcher
        isDesktop
        presetId="code-assistant"
        presets={PRESETS}
        onSelectPreset={onSelectPreset}
      />,
    );
    expect(screen.getByRole("button", { name: "角色预设：编程助手" })).toBeInTheDocument();
  });

  it("仅在传入 onOpenPromptSettings 时渲染设置入口按钮并响应点击", async () => {
    const user = userEvent.setup({ delay: null });
    const onSelectPreset = vi.fn().mockResolvedValue(true);

    const { rerender } = render(
      <PresetSwitcher
        isDesktop
        presetId={null}
        presets={PRESETS}
        onSelectPreset={onSelectPreset}
      />,
    );

    await user.click(screen.getByRole("button", { name: "角色预设：通用" }));
    expect(screen.queryByRole("button", { name: "管理指令与预设" })).toBeNull();

    const onOpenPromptSettings = vi.fn();
    rerender(
      <PresetSwitcher
        isDesktop
        presetId={null}
        presets={PRESETS}
        onSelectPreset={onSelectPreset}
        onOpenPromptSettings={onOpenPromptSettings}
      />,
    );

    const settingsBtn = screen.getByRole("button", { name: "管理指令与预设" });
    await user.click(settingsBtn);
    expect(onOpenPromptSettings).toHaveBeenCalledTimes(1);
    expect(screen.queryByRole("dialog", { name: "角色预设" })).toBeNull();
  });

  it("覆盖禁用锁死、切出页面自动收拢、浏览器预览提示与失败重试告警", async () => {
    const user = userEvent.setup({ delay: null });
    const onSelectPreset = vi.fn().mockResolvedValue(false);
    const onRetryLoad = vi.fn();

    const { rerender } = render(
      <PresetSwitcher
        isDesktop
        active
        presetId={null}
        presets={PRESETS}
        presetsError={{ code: "INTERNAL_ERROR", message: "读取预设目录失败", retryable: true }}
        error={{ code: "INVALID_INPUT", message: "当前会话正在运行，无法切换", retryable: false }}
        onSelectPreset={onSelectPreset}
        onRetryLoad={onRetryLoad}
      />,
    );

    const trigger = screen.getByRole("button", { name: "角色预设：通用" });
    await user.click(trigger);

    const alerts = screen.getAllByRole("alert");
    expect(alerts[0]).toHaveTextContent("读取预设目录失败");
    expect(alerts[1]).toHaveTextContent("当前会话正在运行，无法切换");

    await user.click(screen.getByRole("button", { name: "重试" }));
    expect(onRetryLoad).toHaveBeenCalledTimes(1);

    // active=false 时自动收拢，切回 active=true 不自动弹回
    rerender(
      <PresetSwitcher
        isDesktop
        active={false}
        presetId={null}
        presets={PRESETS}
        onSelectPreset={onSelectPreset}
      />,
    );
    expect(screen.queryByRole("dialog", { name: "角色预设" })).toBeNull();
    rerender(
      <PresetSwitcher
        isDesktop
        active
        presetId={null}
        presets={PRESETS}
        onSelectPreset={onSelectPreset}
      />,
    );
    expect(screen.queryByRole("dialog", { name: "角色预设" })).toBeNull();

    // disabled=true 时胶囊禁用
    rerender(
      <PresetSwitcher
        isDesktop
        disabled
        presetId="code-assistant"
        presets={PRESETS}
        onSelectPreset={onSelectPreset}
      />,
    );
    expect(screen.getByRole("button", { name: "角色预设：编程助手" })).toBeDisabled();

    // 非桌面浏览器预览降级态
    rerender(
      <PresetSwitcher
        isDesktop={false}
        presetId={null}
        presets={[]}
        onSelectPreset={onSelectPreset}
      />,
    );
    await user.click(screen.getByRole("button", { name: "角色预设：通用" }));
    expect(screen.getByRole("status")).toHaveTextContent(
      "当前为浏览器预览模式，切换角色预设仅在桌面应用中可用。",
    );
  });

  it("经 ChatWorkspace -> ChatComposer 透传 onOpenPromptSettings 并在流式运行态锁死胶囊按钮", async () => {
    const user = userEvent.setup({ delay: null });
    const onOpenPromptSettings = vi.fn();
    const baseProps = {
      sessionKey: "sess-ws",
      isDesktop: true,
      onOpenSettings: vi.fn(),
      onOpenPromptSettings,
      runtime: { status: readyStatus, loading: false, error: null },
      preset: {
        presetId: "code-assistant",
        presets: PRESETS,
        loading: false,
        presetsError: null,
        saving: false,
        error: null,
        onSelect: vi.fn().mockResolvedValue(true),
        onClearError: vi.fn(),
      },
    };
    const conversationBase = {
      sessionId: "sess-ws",
      messages: [],
      draft: EMPTY_COMPOSER_DRAFT,
      error: null,
      onDraftChange: vi.fn(),
      onSend: vi.fn(),
      onStop: vi.fn(),
    };

    const { rerender } = render(
      <ChatWorkspace {...baseProps} conversation={{ ...conversationBase, isStreaming: false }} />,
    );

    const trigger = screen.getByRole("button", { name: "角色预设：编程助手" });
    expect(trigger).toBeEnabled();
    await user.click(trigger);
    await user.click(screen.getByRole("button", { name: "管理指令与预设" }));
    expect(onOpenPromptSettings).toHaveBeenCalledTimes(1);

    rerender(
      <ChatWorkspace {...baseProps} conversation={{ ...conversationBase, isStreaming: true }} />,
    );
    expect(screen.getByRole("button", { name: "角色预设：编程助手" })).toBeDisabled();
  });
});
