import { fireEvent, render, screen, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { useState } from "react";
import { describe, expect, it, vi } from "vitest";

import type { ApprovalMode } from "@/types/ipc-common";
import type { ChatMessage } from "@/types/ui-chat";

import { ChatWorkspace } from "./ChatWorkspace";
import { EMPTY_COMPOSER_DRAFT, type ComposerDraft } from "./composer/slash-commands";
import { readyStatus } from "./tests/chat-workspace-fixtures.test.helper";

const SAMPLE_MESSAGES: ChatMessage[] = [
  { id: "u1", role: "user", content: "第一问", createdAtMs: 1_700_000_000_000 },
  {
    id: "a1",
    role: "assistant",
    content: "第一答",
    createdAtMs: 1_700_000_001_000,
    status: "completed",
  },
];

interface HarnessProps {
  initialDraft?: ComposerDraft;
  messages?: ChatMessage[];
  isDesktop?: boolean;
  active?: boolean;
  isStreaming?: boolean;
  isManualCompacting?: boolean;
  approvalMode?: ApprovalMode;
  onSelectApprovalMode?: (mode: ApprovalMode) => Promise<boolean>;
  onSend?: (draft: ComposerDraft) => void;
  onStop?: () => void;
}

function ControlledWorkspace({
  initialDraft = EMPTY_COMPOSER_DRAFT,
  messages = SAMPLE_MESSAGES,
  isDesktop = true,
  active = true,
  isStreaming = false,
  isManualCompacting = false,
  approvalMode = "auto_edit",
  onSelectApprovalMode = vi.fn(async () => true),
  onSend = vi.fn(),
  onStop = vi.fn(),
}: HarnessProps) {
  const [draft, setDraft] = useState<ComposerDraft>(initialDraft);
  return (
    <ChatWorkspace
      sessionKey="sess-slash"
      isDesktop={isDesktop}
      active={active}
      onOpenSettings={vi.fn()}
      runtime={{ status: readyStatus, loading: false, error: null }}
      conversation={{
        messages,
        draft,
        isStreaming,
        error: null,
        onDraftChange: setDraft,
        onSend: () => onSend(draft),
        onStop,
      }}
      approvalMode={{
        mode: approvalMode,
        saving: false,
        error: null,
        onSelect: onSelectApprovalMode,
        onClearError: vi.fn(),
      }}
      compaction={{
        isManualCompacting,
      }}
    />
  );
}

describe("ChatWorkspace 斜杠命令菜单与结构化命令输入态（T-121）", () => {
  it("输入 / 弹出带中文用途说明的菜单，支持中英文模糊过滤、空态提示与点击选中保持聚焦", async () => {
    const user = userEvent.setup({ delay: null });
    const onSend = vi.fn();
    render(<ControlledWorkspace onSend={onSend} />);

    // 保留原生 textbox 角色，不覆写为 combobox。
    const textarea = screen.getByRole("textbox", { name: "输入消息" });
    await user.click(textarea);
    await user.type(textarea, "/");

    const listbox = screen.getByRole("listbox", { name: "斜杠命令" });
    const option = within(listbox).getByRole("option");
    expect(option).toHaveTextContent("/compact");
    expect(option).toHaveTextContent("压缩对话历史");
    expect(option).not.toHaveTextContent("保留重点（可选）");
    expect(option).toHaveAttribute("title", "/compact · 压缩对话历史");
    expect(option).toHaveAttribute("aria-selected", "true");

    // 裸 / 与部分查询 /摘要 均禁用发送按钮，防按 Esc 收起菜单后回车或点击发送误发给模型。
    expect(screen.getByRole("button", { name: "发送" })).toBeDisabled();
    await user.type(textarea, "摘要");
    expect(within(screen.getByRole("listbox", { name: "斜杠命令" })).getByRole("option")).toHaveTextContent(
      "/compact",
    );
    expect(screen.getByRole("button", { name: "发送" })).toBeDisabled();
    await user.keyboard("{Escape}");
    expect(screen.queryByRole("listbox", { name: "斜杠命令" })).toBeNull();
    await user.keyboard("{Enter}");
    expect(onSend).not.toHaveBeenCalled();

    // 未知命令展示中性空态且阻断回车与按钮提交。
    await user.clear(textarea);
    await user.type(textarea, "/compcat");
    expect(screen.getByRole("status")).toHaveTextContent("未找到匹配的命令");
    expect(screen.getByRole("button", { name: "发送" })).toBeDisabled();
    await user.keyboard("{Enter}");
    expect(onSend).not.toHaveBeenCalled();

    // 改回 /co 后按钮仍禁用（防误发），按非 IME Enter 激活命令进入命令态（不直接执行压缩且保持 textarea 聚焦）。
    await user.clear(textarea);
    await user.type(textarea, "/co");
    expect(screen.getByRole("button", { name: "发送" })).toBeDisabled();
    await user.keyboard("{Enter}");

    expect(onSend).not.toHaveBeenCalled();
    expect(screen.queryByRole("listbox", { name: "斜杠命令" })).toBeNull();
    expect(textarea).toHaveFocus();
    expect(textarea).toHaveTextContent("");
    expect(textarea).toHaveAttribute("aria-placeholder", "保留重点（可选），Enter 执行");
    expect(screen.getByRole("button", { name: "退出命令" })).toBeInTheDocument();
    expect(screen.getByText("压缩对话历史")).toBeInTheDocument();

    // 退出后再用鼠标点击选项，同样进入命令态且保持 textarea 聚焦。
    await user.click(screen.getByRole("button", { name: "退出命令" }));
    await user.type(textarea, "/co");
    const compactOption = within(screen.getByRole("listbox", { name: "斜杠命令" })).getByRole(
      "option",
    );
    await user.click(compactOption);
    expect(onSend).not.toHaveBeenCalled();
    expect(textarea).toHaveFocus();
    expect(screen.getByRole("button", { name: "退出命令" })).toBeInTheDocument();

    // 空参即可直接点击主提交按钮或按 Enter 执行 /compact。
    const submitBtn = screen.getByRole("button", { name: "执行 /compact" });
    expect(submitBtn).toBeEnabled();
    await user.click(submitBtn);
    expect(onSend).toHaveBeenLastCalledWith({ commandId: "compact", text: "" });
  });

  it("键盘导航（Arrow/Home/End/Tab/Enter）与 IME 守卫、空格/粘贴自动解析、三条退出路径均生效", async () => {
    const user = userEvent.setup({ delay: null });
    const onSend = vi.fn();
    render(<ControlledWorkspace onSend={onSend} />);

    const scrollIntoView = vi.fn();
    const originalScrollIntoView = HTMLElement.prototype.scrollIntoView;
    HTMLElement.prototype.scrollIntoView = scrollIntoView;
    try {
      const editor = screen.getByRole("textbox", { name: "输入消息" });
      await user.click(editor);
      await user.type(editor, "/");

      const option = within(screen.getByRole("listbox", { name: "斜杠命令" })).getByRole("option");
      expect(scrollIntoView).toHaveBeenCalledWith({ block: "nearest" });

      fireEvent.keyDown(editor, { key: "ArrowDown" });
      fireEvent.keyDown(editor, { key: "ArrowUp" });
      fireEvent.keyDown(editor, { key: "Home" });
      fireEvent.keyDown(editor, { key: "End" });
      expect(option).toHaveAttribute("aria-selected", "true");

      // IME 合成态按 Enter 不选中也不发送。
      const composingEnter = new KeyboardEvent("keydown", {
        key: "Enter",
        bubbles: true,
        cancelable: true,
      });
      Object.defineProperty(composingEnter, "isComposing", { value: true });
      fireEvent(editor, composingEnter);
      expect(screen.getByRole("listbox", { name: "斜杠命令" })).toBeInTheDocument();
      expect(onSend).not.toHaveBeenCalled();

      // 非 Shift Tab 选中高亮命令进入命令态。
      await user.keyboard("{Tab}");
      expect(screen.getByRole("button", { name: "退出命令" })).toBeInTheDocument();
      expect(onSend).not.toHaveBeenCalled();

      // 路径 ①：点击胶囊 × 退出命令态并保留已输入的文本。
      await user.type(editor, "保留接口设计");
      await user.click(screen.getByRole("button", { name: "退出命令" }));
      expect(screen.queryByRole("button", { name: "退出命令" })).toBeNull();
      expect(editor).toHaveTextContent("保留接口设计");
      expect(editor).toHaveFocus();

      // 空格触发大小写不敏感进入命令态，验证路径 ②：行首无选区 Backspace 退出，非行首不退出。
      await user.clear(editor);
      await user.type(editor, "/COMPACT ");
      expect(screen.getByRole("button", { name: "退出命令" })).toBeInTheDocument();
      await user.type(editor, "abc");
      const setRange = (start: number, end: number) => {
        const textNode = editor.firstChild;
        if (!textNode) throw new Error("缺少文本节点");
        const range = document.createRange();
        range.setStart(textNode, start);
        range.setEnd(textNode, end);
        const sel = window.getSelection();
        sel?.removeAllRanges();
        sel?.addRange(range);
      };
      setRange(1, 2);
      fireEvent.keyDown(editor, { key: "Backspace" });
      expect(screen.getByRole("button", { name: "退出命令" })).toBeInTheDocument();

      setRange(0, 0);
      fireEvent.keyDown(editor, { key: "Backspace" });
      expect(screen.queryByRole("button", { name: "退出命令" })).toBeNull();
      expect(editor).toHaveTextContent("abc");

      // 整段粘贴 /compact 保留重点 进入命令态并可提交，再验证路径 ③：Escape 退出命令态。
      await user.clear(editor);
      await user.paste("/compact 保留重点");
      expect(screen.getByRole("button", { name: "退出命令" })).toBeInTheDocument();
      expect(editor).toHaveTextContent("保留重点");
      await user.keyboard("{Enter}");
      expect(onSend).toHaveBeenLastCalledWith({ commandId: "compact", text: "保留重点" });

      await user.keyboard("{Escape}");
      expect(screen.queryByRole("button", { name: "退出命令" })).toBeNull();
      expect(editor).toHaveTextContent("保留重点");
    } finally {
      HTMLElement.prototype.scrollIntoView = originalScrollIntoView;
    }
  });

  it("多段路径 /usr/local/bin 自动退出菜单并按普通消息发送", async () => {
    const user = userEvent.setup({ delay: null });
    const onSend = vi.fn();
    render(<ControlledWorkspace onSend={onSend} />);

    const textarea = screen.getByRole("textbox", { name: "输入消息" });
    await user.click(textarea);
    await user.type(textarea, "/usr");
    expect(screen.getByRole("status")).toHaveTextContent("未找到匹配的命令");

    await user.type(textarea, "/local/bin");
    expect(screen.queryByRole("status")).toBeNull();
    expect(screen.queryByRole("listbox", { name: "斜杠命令" })).toBeNull();
    expect(screen.getByRole("button", { name: "发送" })).toBeEnabled();

    await user.keyboard("{Enter}");
    expect(onSend).toHaveBeenCalledWith({ commandId: null, text: "/usr/local/bin" });
  });

  it("菜单展开时显式拦截 Shift+Tab 防误切权限模式，Escape 优先关闭菜单，切页/忙碌态自动关闭且不弹回", async () => {
    const user = userEvent.setup({ delay: null });
    const onSelectApprovalMode = vi.fn(async () => true);
    const parentEscape = vi.fn();
    const { rerender } = render(
      <div
        onKeyDown={(event) => {
          if (event.key === "Escape") parentEscape();
        }}
      >
        <ControlledWorkspace
          approvalMode="auto_edit"
          onSelectApprovalMode={onSelectApprovalMode}
        />
      </div>,
    );

    const textarea = screen.getByRole("textbox", { name: "输入消息" });
    await user.click(textarea);
    await user.type(textarea, "/");
    expect(screen.getByRole("listbox", { name: "斜杠命令" })).toBeInTheDocument();

    // 菜单展开时 Shift+Tab 被拦截，不切换权限模式。
    const shiftTab = new KeyboardEvent("keydown", {
      key: "Tab",
      shiftKey: true,
      bubbles: true,
      cancelable: true,
    });
    textarea.dispatchEvent(shiftTab);
    expect(shiftTab.defaultPrevented).toBe(true);
    expect(onSelectApprovalMode).not.toHaveBeenCalled();

    // 捕获阶段 Escape 优先关闭菜单，不冒泡至外层。
    await user.keyboard("{Escape}");
    expect(screen.queryByRole("listbox", { name: "斜杠命令" })).toBeNull();
    expect(parentEscape).not.toHaveBeenCalled();

    // 菜单关闭后 Shift+Tab 恢复正常切换权限模式。
    const shiftTabClosed = new KeyboardEvent("keydown", {
      key: "Tab",
      shiftKey: true,
      bubbles: true,
      cancelable: true,
    });
    textarea.dispatchEvent(shiftTabClosed);
    expect(shiftTabClosed.defaultPrevented).toBe(true);
    expect(onSelectApprovalMode).toHaveBeenCalledWith("full_auto");

    // 再次打开菜单后点击外部关闭，再编辑输入重新弹出，切离对话页（active=false）后恢复前台不意外弹回。
    await user.type(textarea, "c");
    expect(screen.getByRole("listbox", { name: "斜杠命令" })).toBeInTheDocument();
    fireEvent.pointerDown(document.body);
    expect(screen.queryByRole("listbox", { name: "斜杠命令" })).toBeNull();
    await user.type(textarea, "o");
    expect(screen.getByRole("listbox", { name: "斜杠命令" })).toBeInTheDocument();
    rerender(
      <div>
        <ControlledWorkspace
          active={false}
          approvalMode="auto_edit"
          onSelectApprovalMode={onSelectApprovalMode}
        />
      </div>,
    );
    expect(screen.queryByRole("listbox", { name: "斜杠命令" })).toBeNull();
    rerender(
      <div>
        <ControlledWorkspace
          active
          approvalMode="auto_edit"
          onSelectApprovalMode={onSelectApprovalMode}
        />
      </div>,
    );
    expect(screen.queryByRole("listbox", { name: "斜杠命令" })).toBeNull();
  });

  it("空会话下菜单清晰标注不可用原因，点击或按 Enter/Tab 不进入命令态且不误发", async () => {
    const user = userEvent.setup({ delay: null });
    const onSend = vi.fn();
    render(<ControlledWorkspace messages={[]} onSend={onSend} />);

    const textarea = screen.getByRole("textbox", { name: "输入消息" });
    await user.click(textarea);
    await user.type(textarea, "/");

    const option = within(screen.getByRole("listbox", { name: "斜杠命令" })).getByRole("option");
    expect(option).toHaveAttribute("aria-disabled", "true");
    expect(option).toHaveTextContent("暂无历史消息");
    expect(option).toHaveAttribute("title", "/compact · 压缩对话历史（暂无历史消息）");

    await user.click(option);
    await user.keyboard("{Tab}{Enter}");
    expect(screen.queryByRole("button", { name: "退出命令" })).toBeNull();
    expect(screen.getByRole("button", { name: "发送" })).toBeDisabled();
    expect(onSend).not.toHaveBeenCalled();
  });

  it("斜杠菜单展开时点击输入舱底栏选择器会立即关闭斜杠菜单，避免双浮层叠加", async () => {
    const user = userEvent.setup({ delay: null });
    render(<ControlledWorkspace />);

    const textarea = screen.getByRole("textbox", { name: "输入消息" });
    await user.click(textarea);
    await user.type(textarea, "/");
    expect(screen.getByRole("listbox", { name: "斜杠命令" })).toBeInTheDocument();

    // 点击模型选择器：斜杠菜单关闭且模型弹窗正常打开。
    await user.click(screen.getByRole("button", { name: "模型配置：claude-sonnet-4-5" }));
    expect(screen.queryByRole("listbox", { name: "斜杠命令" })).toBeNull();
    expect(screen.getByRole("dialog", { name: "切换模型" })).toBeInTheDocument();
    await user.keyboard("{Escape}");

    // 再次触发斜杠菜单后点击工作区与权限模式选择器，均不产生双浮层重叠。
    await user.click(textarea);
    await user.type(textarea, "c");
    expect(screen.getByRole("listbox", { name: "斜杠命令" })).toBeInTheDocument();
    await user.click(screen.getByRole("button", { name: "绑定会话工作区" }));
    expect(screen.queryByRole("listbox", { name: "斜杠命令" })).toBeNull();
    expect(screen.getByRole("dialog", { name: "会话工作区" })).toBeInTheDocument();
    await user.keyboard("{Escape}");

    await user.click(textarea);
    await user.type(textarea, "o");
    expect(screen.getByRole("listbox", { name: "斜杠命令" })).toBeInTheDocument();
    await user.click(screen.getByRole("button", { name: "权限模式：标准协作" }));
    expect(screen.queryByRole("listbox", { name: "斜杠命令" })).toBeNull();
    expect(screen.getByRole("dialog", { name: "会话权限模式" })).toBeInTheDocument();
  });
});
