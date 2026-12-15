import { fireEvent, render, screen, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { useRef, useState } from "react";
import { describe, expect, it, vi } from "vitest";

import { Button } from "./button";
import { Dialog } from "./dialog";
import { Select } from "./select";

function DialogHarness({
  closeDisabled = false,
  useInitialFocusOnCancel = false,
  onSubmit,
  withSelect = false,
}: {
  closeDisabled?: boolean;
  useInitialFocusOnCancel?: boolean;
  onSubmit?: () => void;
  withSelect?: boolean;
}) {
  const [open, setOpen] = useState(false);
  const [selected, setSelected] = useState("a");
  const cancelRef = useRef<HTMLButtonElement>(null);

  return (
    <div>
      <button type="button" onClick={() => setOpen(true)}>
        打开弹窗
      </button>
      <Dialog
        open={open}
        title="测试对话框"
        description="这是一段对话框说明"
        closeDisabled={closeDisabled}
        {...(useInitialFocusOnCancel ? { initialFocusRef: cancelRef } : {})}
        {...(onSubmit
          ? {
              onSubmit: (event) => {
                event.preventDefault();
                onSubmit();
              },
            }
          : {})}
        onClose={() => setOpen(false)}
        footer={
          <div className="flex items-center justify-end gap-2">
            <Button ref={cancelRef} variant="outline" onClick={() => setOpen(false)}>
              取消
            </Button>
            <Button type={onSubmit ? "submit" : "button"} variant="ink">
              确定
            </Button>
          </div>
        }
      >
        <div className="space-y-3">
          <label htmlFor="dialog-name">名称</label>
          <input id="dialog-name" type="text" defaultValue="默认名称" />
          {withSelect && (
            <Select
              aria-label="类型"
              value={selected}
              options={[
                { value: "a", label: "选项甲" },
                { value: "b", label: "选项乙" },
              ]}
              onValueChange={setSelected}
            />
          )}
        </div>
      </Dialog>
    </div>
  );
}

describe("Dialog 模态对话框原语", () => {
  it("打开时经 Portal 挂载于 document.body、支持 initialFocusRef，关闭后归还焦点至触发按钮", async () => {
    const user = userEvent.setup({ delay: null });
    const { container } = render(<DialogHarness useInitialFocusOnCancel />);

    expect(screen.queryByRole("dialog")).toBeNull();

    const trigger = screen.getByRole("button", { name: "打开弹窗" });
    await user.click(trigger);

    const dialog = screen.getByRole("dialog", { name: "测试对话框" });
    // 验证确实经 createPortal 挂载至 document.body 而非滞留在原容器内。
    expect(container.querySelector('[role="dialog"]')).toBeNull();
    expect(dialog.parentElement?.parentElement).toBe(document.body);
    expect(dialog).toHaveAttribute("aria-modal", "true");
    expect(dialog).toHaveAccessibleDescription("这是一段对话框说明");
    expect(within(dialog).getByRole("button", { name: "取消" })).toHaveFocus();

    // 点击内容区不关闭，点击关闭按钮后关闭并归还焦点。
    await user.click(within(dialog).getByLabelText("名称"));
    expect(screen.getByRole("dialog", { name: "测试对话框" })).toBeInTheDocument();

    await user.click(within(dialog).getByRole("button", { name: "关闭对话框" }));
    expect(screen.queryByRole("dialog")).toBeNull();
    expect(trigger).toHaveFocus();
  });

  it("在面板内输入框按下并拖拽至遮罩松手触发 click 时不误关弹窗", async () => {
    const user = userEvent.setup({ delay: null });
    render(<DialogHarness />);

    await user.click(screen.getByRole("button", { name: "打开弹窗" }));
    const dialog = screen.getByRole("dialog", { name: "测试对话框" });
    const nameInput = within(dialog).getByLabelText("名称");
    const backdrop = dialog.parentElement as HTMLElement;

    // 模拟在输入框内拖选文本并将鼠标拖出弹窗到遮罩上松开，浏览器在共同祖先 backdrop 上派发 click。
    fireEvent.mouseDown(nameInput);
    fireEvent.mouseUp(backdrop);
    fireEvent.click(backdrop);

    expect(screen.getByRole("dialog", { name: "测试对话框" })).toBeInTheDocument();

    // 直接点击遮罩层（mouseDown 与 click 均落在遮罩）仍正常关闭。
    await user.click(backdrop);
    expect(screen.queryByRole("dialog")).toBeNull();
  });

  it("支持 Tab / Shift+Tab 焦点陷阱、点击遮罩关闭与表单回车提交", async () => {
    const user = userEvent.setup({ delay: null });
    const onSubmit = vi.fn();
    render(<DialogHarness onSubmit={onSubmit} />);

    await user.click(screen.getByRole("button", { name: "打开弹窗" }));
    const dialog = screen.getByRole("dialog", { name: "测试对话框" });

    // 未指定 initialFocusRef 时默认聚焦首个内容区控件而非右上角关闭按钮。
    const nameInput = within(dialog).getByLabelText("名称");
    expect(nameInput).toHaveFocus();

    // 在输入框内按 Enter 触发弹窗表单提交。
    await user.keyboard("{Enter}");
    expect(onSubmit).toHaveBeenCalledOnce();

    // Tab 到达末个可聚焦按钮后再按 Tab 绕回弹窗首控件；Shift+Tab 反向绕回末控件。
    const closeBtn = within(dialog).getByRole("button", { name: "关闭对话框" });
    const confirmBtn = within(dialog).getByRole("button", { name: "确定" });
    confirmBtn.focus();
    await user.tab();
    expect(closeBtn).toHaveFocus();
    await user.tab({ shift: true });
    expect(confirmBtn).toHaveFocus();

    // 点击遮罩层关闭弹窗。
    const backdrop = dialog.parentElement as HTMLElement;
    await user.click(backdrop);
    expect(screen.queryByRole("dialog")).toBeNull();
  });

  it("弹窗内展开 Select 时按 Escape 仅关闭 Select，再按一次 Escape 才关闭 Dialog", async () => {
    const user = userEvent.setup({ delay: null });
    render(<DialogHarness withSelect />);

    await user.click(screen.getByRole("button", { name: "打开弹窗" }));
    const dialog = screen.getByRole("dialog", { name: "测试对话框" });

    const selectTrigger = within(dialog).getByRole("combobox", { name: "类型" });
    await user.click(selectTrigger);
    expect(screen.getByRole("listbox")).toBeInTheDocument();

    // 第一次 Escape 被 Select 捕获关闭，Dialog 保持打开且焦点回到 Select 触发器。
    await user.keyboard("{Escape}");
    expect(screen.queryByRole("listbox")).toBeNull();
    expect(screen.getByRole("dialog", { name: "测试对话框" })).toBeInTheDocument();
    expect(selectTrigger).toHaveFocus();

    // 第二次 Escape 关闭 Dialog。
    await user.keyboard("{Escape}");
    expect(screen.queryByRole("dialog")).toBeNull();
  });

  it("调用方 onSubmit 未显式 preventDefault 时，Dialog 仍阻止原生表单提交避免整页重载", () => {
    const onSubmit = vi.fn();
    render(
      <Dialog
        open
        title="表单防刷新测试"
        onClose={() => undefined}
        onSubmit={() => {
          onSubmit();
        }}
        footer={
          <Button type="submit" variant="ink">
            提交
          </Button>
        }
      >
        <input aria-label="字段" type="text" defaultValue="abc" />
      </Dialog>,
    );

    const dialog = screen.getByRole("dialog", { name: "表单防刷新测试" });
    const form = dialog.querySelector("form");
    expect(form).not.toBeNull();
    if (!form) return;

    const submitEvent = new Event("submit", { bubbles: true, cancelable: true });
    form.dispatchEvent(submitEvent);

    expect(submitEvent.defaultPrevented).toBe(true);
    expect(onSubmit).toHaveBeenCalledOnce();
  });

  it("closeDisabled 为 true 时禁止通过关闭按钮、遮罩与 Escape 关闭", async () => {
    const user = userEvent.setup({ delay: null });
    render(<DialogHarness closeDisabled />);

    await user.click(screen.getByRole("button", { name: "打开弹窗" }));
    const dialog = screen.getByRole("dialog", { name: "测试对话框" });
    expect(within(dialog).getByRole("button", { name: "关闭对话框" })).toBeDisabled();

    await user.keyboard("{Escape}");
    expect(screen.getByRole("dialog", { name: "测试对话框" })).toBeInTheDocument();

    const backdrop = dialog.parentElement as HTMLElement;
    await user.click(backdrop);
    expect(screen.getByRole("dialog", { name: "测试对话框" })).toBeInTheDocument();
  });

  it("支持通过 headerActions 在关闭按钮左侧挂载顶栏操作并参与键盘焦点循环", async () => {
    const user = userEvent.setup({ delay: null });
    const onAction = vi.fn();
    const onClose = vi.fn();

    render(
      <Dialog
        open
        title="带顶栏操作的对话框"
        onClose={onClose}
        headerActions={
          <Button variant="plain" size="icon-md" aria-label="顶栏操作" onClick={onAction}>
            动作
          </Button>
        }
      >
        <p>仅展示内容</p>
      </Dialog>,
    );

    const dialog = screen.getByRole("dialog", { name: "带顶栏操作的对话框" });
    const actionBtn = within(dialog).getByRole("button", { name: "顶栏操作" });
    const closeBtn = within(dialog).getByRole("button", { name: "关闭对话框" });

    // headerActions 渲染于关闭按钮左侧（DOM 先序且在同一顶栏动作容器中）。
    expect(actionBtn.compareDocumentPosition(closeBtn) & Node.DOCUMENT_POSITION_FOLLOWING).toBeTruthy();

    // 内容区无可聚焦控件时默认落焦于顶栏首个可用动作，且 Tab 在顶栏动作与关闭按钮间循环。
    expect(actionBtn).toHaveFocus();
    await user.click(actionBtn);
    expect(onAction).toHaveBeenCalledOnce();
    expect(onClose).not.toHaveBeenCalled();

    actionBtn.focus();
    await user.tab();
    expect(closeBtn).toHaveFocus();
    await user.tab();
    expect(actionBtn).toHaveFocus();
  });
});
