import { fireEvent, render, screen, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { describe, expect, it, vi } from "vitest";

import type { ApprovalMode, IpcError } from "@/types/ipc-common";

import { ChatWorkspace } from "./ChatWorkspace";
import { EMPTY_COMPOSER_DRAFT } from "./composer/slash-commands";
import { readyStatus } from "./tests/chat-workspace-fixtures.test.helper";

function renderWithApprovalMode(overrides?: {
  isDesktop?: boolean;
  active?: boolean;
  sessionKey?: string;
  mode?: ApprovalMode;
  saving?: boolean;
  error?: IpcError | null;
  isStreaming?: boolean;
  isManualCompacting?: boolean;
  sessionLoading?: boolean;
  rewindBusy?: boolean;
  onSelectMode?: (mode: ApprovalMode) => Promise<boolean>;
  onClearError?: () => void;
}) {
  return render(
    <ChatWorkspace
      sessionKey={overrides?.sessionKey ?? "sess-1"}
      isDesktop={overrides?.isDesktop ?? true}
      active={overrides?.active ?? true}
      onOpenSettings={vi.fn()}
      runtime={{
        status: readyStatus,
        loading: false,
        error: null,
      }}
      conversation={{
        loading: overrides?.sessionLoading ?? false,
        messages: [],
        draft: EMPTY_COMPOSER_DRAFT,
        isStreaming: overrides?.isStreaming ?? false,
        error: null,
        onDraftChange: vi.fn(),
        onSend: vi.fn(),
        onStop: vi.fn(),
      }}
      approvalMode={{
        mode: overrides?.mode ?? "auto_edit",
        saving: overrides?.saving ?? false,
        error: overrides?.error ?? null,
        onSelect: overrides?.onSelectMode ?? vi.fn(async () => true),
        onClearError: overrides?.onClearError ?? vi.fn(),
      }}
      rewind={{
        busy: overrides?.rewindBusy ?? false,
      }}
    />,
  );
}

describe("ChatWorkspace 权限模式胶囊、Shift+Tab 快捷键与 read_only 克制提示", () => {
  it("胶囊浮层展示三档语义选项、支持点击切换/同项直关/键盘导航及错误留存", async () => {
    const user = userEvent.setup({ delay: null });
    const onSelectMode = vi.fn(async () => true);
    const onClearError = vi.fn();

    const { rerender } = renderWithApprovalMode({
      mode: "auto_edit",
      onSelectMode,
      onClearError,
    });

    const trigger = screen.getByRole("button", { name: "权限模式：标准协作" });
    expect(trigger).toHaveTextContent("标准协作");
    expect(document.querySelector("[data-read-only-hint]")).toBeNull();

    await user.click(trigger);
    const dialog = screen.getByRole("dialog", { name: "会话权限模式" });
    const radios = within(dialog).getAllByRole("radio");
    expect(radios).toHaveLength(3);
    expect(radios[0]).toHaveTextContent("仅查看");
    expect(radios[1]).toHaveTextContent("标准协作");
    expect(radios[2]).toHaveTextContent("完全自主");
    const currentRadio = radios[1];
    if (!currentRadio) throw new Error("expected second radio");
    expect(currentRadio).toHaveAttribute("aria-checked", "true");

    // 点击当前已选中档位直接收起且不发 IPC。
    await user.click(currentRadio);
    expect(onSelectMode).not.toHaveBeenCalled();
    expect(screen.queryByRole("dialog", { name: "会话权限模式" })).toBeNull();

    // 重新打开后使用方向键导航，并按 Escape 关闭且回焦触发按钮。
    await user.click(trigger);
    const reopenedDialog = screen.getByRole("dialog", { name: "会话权限模式" });
    const reopenedRadios = within(reopenedDialog).getAllByRole("radio");
    const firstRadio = reopenedRadios[0];
    const secondRadio = reopenedRadios[1];
    const thirdRadio = reopenedRadios[2];
    if (!firstRadio || !secondRadio || !thirdRadio) throw new Error("expected 3 radios");
    firstRadio.focus();
    fireEvent.keyDown(firstRadio, { key: "ArrowDown" });
    expect(secondRadio).toHaveFocus();
    fireEvent.keyDown(secondRadio, { key: "End" });
    expect(thirdRadio).toHaveFocus();
    await user.keyboard("{Escape}");
    expect(screen.queryByRole("dialog", { name: "会话权限模式" })).toBeNull();
    expect(trigger).toHaveFocus();

    // 点击右上角关闭按钮关闭面板并归焦触发胶囊。
    await user.click(trigger);
    await user.click(screen.getByRole("button", { name: "关闭权限模式面板" }));
    expect(screen.queryByRole("dialog", { name: "会话权限模式" })).toBeNull();
    expect(trigger).toHaveFocus();

    // 切换失败时保持浮层打开并内联显示错误；成功切换后关闭并按模式呈现 read_only 克制单行提示。
    onSelectMode.mockResolvedValueOnce(false);
    await user.click(trigger);
    await user.click(screen.getByRole("radio", { name: /仅查看/ }));
    expect(onSelectMode).toHaveBeenCalledWith("read_only");
    expect(screen.getByRole("dialog", { name: "会话权限模式" })).toBeInTheDocument();

    rerender(
      <ChatWorkspace
        sessionKey="sess-1"
        isDesktop
        active
        onOpenSettings={vi.fn()}
        runtime={{ status: readyStatus, loading: false, error: null }}
        conversation={{
          loading: false,
          messages: [],
          draft: EMPTY_COMPOSER_DRAFT,
          isStreaming: false,
          error: null,
          onDraftChange: vi.fn(),
          onSend: vi.fn(),
          onStop: vi.fn(),
        }}
        approvalMode={{
          mode: "auto_edit",
          saving: false,
          error: { code: "RUN_ALREADY_ACTIVE", message: "当前会话仍在运行", retryable: false },
          onSelect: onSelectMode,
          onClearError,
        }}
      />,
    );
    expect(within(screen.getByRole("dialog", { name: "会话权限模式" })).getByRole("alert")).toHaveTextContent(
      "当前会话仍在运行",
    );

    onSelectMode.mockResolvedValueOnce(true);
    await user.click(screen.getByRole("radio", { name: /仅查看/ }));
    expect(screen.queryByRole("dialog", { name: "会话权限模式" })).toBeNull();

    rerender(
      <ChatWorkspace
        sessionKey="sess-1"
        isDesktop
        active
        onOpenSettings={vi.fn()}
        runtime={{ status: readyStatus, loading: false, error: null }}
        conversation={{
          loading: false,
          messages: [],
          draft: EMPTY_COMPOSER_DRAFT,
          isStreaming: false,
          error: null,
          onDraftChange: vi.fn(),
          onSend: vi.fn(),
          onStop: vi.fn(),
        }}
        approvalMode={{
          mode: "read_only",
          saving: false,
          error: null,
          onSelect: onSelectMode,
          onClearError,
        }}
      />,
    );
    const hint = document.querySelector("[data-read-only-hint]");
    expect(hint).not.toBeNull();
    expect(hint).toHaveTextContent("仅查看模式：禁止修改文件与执行命令");
  });

  it("Shift+Tab 仅在 <textarea> 非 IME/非忙碌/无弹窗时循环切换模式，其他场景绝不拦截", async () => {
    const user = userEvent.setup({ delay: null });
    let currentMode: ApprovalMode = "read_only";
    const onSelectMode = vi.fn(async (next: ApprovalMode) => {
      currentMode = next;
      return true;
    });

    const renderCurrent = (extra?: {
      isStreaming?: boolean;
      isManualCompacting?: boolean;
      rewindBusy?: boolean;
      isDesktop?: boolean;
      error?: IpcError | null;
    }) => (
      <ChatWorkspace
        sessionKey="sess-kbd"
        isDesktop={extra?.isDesktop ?? true}
        active
        onOpenSettings={vi.fn()}
        runtime={{ status: readyStatus, loading: false, error: null }}
        conversation={{
          loading: false,
          messages: [],
          draft: EMPTY_COMPOSER_DRAFT,
          isStreaming: extra?.isStreaming ?? false,
          error: null,
          onDraftChange: vi.fn(),
          onSend: vi.fn(),
          onStop: vi.fn(),
        }}
        approvalMode={{
          mode: currentMode,
          saving: false,
          error: extra?.error ?? null,
          onSelect: onSelectMode,
          onClearError: vi.fn(),
        }}
        rewind={{ busy: extra?.rewindBusy ?? false }}
        compaction={{ isManualCompacting: extra?.isManualCompacting ?? false }}
      />
    );

    const { rerender } = render(renderCurrent());
    const textarea = screen.getByLabelText("输入消息");
    textarea.focus();

    // 1. read_only -> auto_edit -> full_auto -> read_only 三档循环。
    const ev1 = new KeyboardEvent("keydown", { key: "Tab", shiftKey: true, bubbles: true, cancelable: true });
    textarea.dispatchEvent(ev1);
    expect(ev1.defaultPrevented).toBe(true);
    expect(onSelectMode).toHaveBeenLastCalledWith("auto_edit");
    rerender(renderCurrent());

    const ev2 = new KeyboardEvent("keydown", { key: "Tab", shiftKey: true, bubbles: true, cancelable: true });
    textarea.dispatchEvent(ev2);
    expect(onSelectMode).toHaveBeenLastCalledWith("full_auto");
    rerender(renderCurrent());

    const ev3 = new KeyboardEvent("keydown", { key: "Tab", shiftKey: true, bubbles: true, cancelable: true });
    textarea.dispatchEvent(ev3);
    expect(onSelectMode).toHaveBeenLastCalledWith("read_only");
    rerender(renderCurrent());
    expect(onSelectMode).toHaveBeenCalledTimes(3);

    // 2. 中文 IME 合成态按 Shift+Tab 不切换。
    const imeEvent = new KeyboardEvent("keydown", { key: "Tab", shiftKey: true, bubbles: true, cancelable: true });
    Object.defineProperty(imeEvent, "isComposing", { value: true });
    textarea.dispatchEvent(imeEvent);
    expect(imeEvent.defaultPrevented).toBe(false);
    expect(onSelectMode).toHaveBeenCalledTimes(3);

    // 3. 焦点在 <textarea> 外的胶囊按钮上按 Shift+Tab 不切换模式且不阻止标准焦点遍历。
    const modeTrigger = screen.getByRole("button", { name: "权限模式：仅查看" });
    modeTrigger.focus();
    const outsideEvent = new KeyboardEvent("keydown", { key: "Tab", shiftKey: true, bubbles: true, cancelable: true });
    modeTrigger.dispatchEvent(outsideEvent);
    expect(outsideEvent.defaultPrevented).toBe(false);
    expect(onSelectMode).toHaveBeenCalledTimes(3);

    // 4. 开启浮层（如 ModelSwitcher）时，即使在 <textarea> 上按 Shift+Tab 也不触发。
    await user.click(screen.getByRole("button", { name: "模型配置：claude-sonnet-4-5" }));
    expect(screen.getByRole("dialog", { name: "切换模型" })).toBeInTheDocument();
    const withDialogEvent = new KeyboardEvent("keydown", { key: "Tab", shiftKey: true, bubbles: true, cancelable: true });
    textarea.dispatchEvent(withDialogEvent);
    expect(withDialogEvent.defaultPrevented).toBe(false);
    expect(onSelectMode).toHaveBeenCalledTimes(3);
    await user.keyboard("{Escape}");

    // 5. 运行中、压缩中、回退弹窗中或工作区保存中按 Shift+Tab 均不触发；工作区与权限模式保存互锁禁用对方控件。
    rerender(renderCurrent({ isStreaming: true }));
    textarea.dispatchEvent(new KeyboardEvent("keydown", { key: "Tab", shiftKey: true, bubbles: true, cancelable: true }));
    rerender(renderCurrent({ isManualCompacting: true }));
    textarea.dispatchEvent(new KeyboardEvent("keydown", { key: "Tab", shiftKey: true, bubbles: true, cancelable: true }));
    rerender(renderCurrent({ rewindBusy: true }));
    textarea.dispatchEvent(new KeyboardEvent("keydown", { key: "Tab", shiftKey: true, bubbles: true, cancelable: true }));
    rerender(
      <ChatWorkspace
        sessionKey="sess-kbd"
        isDesktop
        active
        onOpenSettings={vi.fn()}
        runtime={{ status: readyStatus, loading: false, error: null }}
        conversation={{
          loading: false,
          messages: [],
          draft: EMPTY_COMPOSER_DRAFT,
          isStreaming: false,
          error: null,
          onDraftChange: vi.fn(),
          onSend: vi.fn(),
          onStop: vi.fn(),
        }}
        workspace={{
          root: null,
          recent: [],
          saving: true,
          error: null,
          onPick: vi.fn(async () => true),
          onClear: vi.fn(async () => true),
          onClearError: vi.fn(),
        }}
        approvalMode={{
          mode: currentMode,
          saving: false,
          error: null,
          onSelect: onSelectMode,
          onClearError: vi.fn(),
        }}
      />,
    );
    expect(screen.getByRole("button", { name: "权限模式：仅查看" })).toBeDisabled();
    textarea.dispatchEvent(new KeyboardEvent("keydown", { key: "Tab", shiftKey: true, bubbles: true, cancelable: true }));
    expect(onSelectMode).toHaveBeenCalledTimes(3);

    rerender(
      <ChatWorkspace
        sessionKey="sess-kbd"
        isDesktop
        active
        onOpenSettings={vi.fn()}
        runtime={{ status: readyStatus, loading: false, error: null }}
        conversation={{
          loading: false,
          messages: [],
          draft: EMPTY_COMPOSER_DRAFT,
          isStreaming: false,
          error: null,
          onDraftChange: vi.fn(),
          onSend: vi.fn(),
          onStop: vi.fn(),
        }}
        workspace={{
          root: null,
          recent: [],
          saving: false,
          error: null,
          onPick: vi.fn(async () => true),
          onClear: vi.fn(async () => true),
          onClearError: vi.fn(),
        }}
        approvalMode={{
          mode: currentMode,
          saving: true,
          error: null,
          onSelect: onSelectMode,
          onClearError: vi.fn(),
        }}
      />,
    );
    expect(screen.getByRole("button", { name: "绑定会话工作区" })).toBeDisabled();

    // 6. 浮层关闭时发生切换报错，输入舱上方展示单处错误条。
    rerender(
      renderCurrent({
        error: { code: "RUN_ALREADY_ACTIVE", message: "切换模式失败", retryable: false },
      }),
    );
    expect(screen.getByRole("alert")).toHaveTextContent("切换模式失败");
    expect(screen.getByRole("button", { name: "关闭权限模式错误提示" })).toBeVisible();
  });

  it("浏览器预览模式打开权限模式浮层展示仅桌面可用提示，切离对话或禁用时自动收起", async () => {
    const user = userEvent.setup({ delay: null });
    const { rerender } = renderWithApprovalMode({ isDesktop: false, mode: "auto_edit" });

    await user.click(screen.getByRole("button", { name: "权限模式：标准协作" }));
    expect(screen.getByRole("dialog", { name: "会话权限模式" })).toHaveTextContent(
      /浏览器预览.*仅在桌面应用/,
    );

    // 切离对话页（active=false）时浮层自动收敛。
    rerender(
      <ChatWorkspace
        sessionKey="sess-1"
        isDesktop
        active={false}
        onOpenSettings={vi.fn()}
        runtime={{ status: readyStatus, loading: false, error: null }}
        conversation={{
          loading: false,
          messages: [],
          draft: EMPTY_COMPOSER_DRAFT,
          isStreaming: false,
          error: null,
          onDraftChange: vi.fn(),
          onSend: vi.fn(),
          onStop: vi.fn(),
        }}
        approvalMode={{
          mode: "auto_edit",
          saving: false,
          error: null,
          onSelect: vi.fn(async () => true),
          onClearError: vi.fn(),
        }}
      />,
    );
    expect(screen.queryByRole("dialog", { name: "会话权限模式" })).toBeNull();
  });
});
