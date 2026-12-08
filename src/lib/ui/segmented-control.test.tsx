import { render, screen } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { useState } from "react";
import { describe, expect, it, vi } from "vitest";

import { SegmentedControl, type SegmentedOption } from "./segmented-control";

const OPTIONS: readonly SegmentedOption<"allow" | "ask" | "deny">[] = [
  { value: "allow", label: "允许" },
  { value: "ask", label: "询问" },
  { value: "deny", label: "拒绝" },
];

function ControlledSegmented({
  initial = "allow",
  options = OPTIONS,
  disabled = false,
  onSpy,
}: {
  initial?: "allow" | "ask" | "deny";
  options?: readonly SegmentedOption<"allow" | "ask" | "deny">[];
  disabled?: boolean;
  onSpy: (next: "allow" | "ask" | "deny") => void;
}) {
  const [value, setValue] = useState<"allow" | "ask" | "deny">(initial);
  return (
    <SegmentedControl
      aria-label="读取文件权限"
      value={value}
      options={options}
      disabled={disabled}
      onValueChange={(next) => {
        setValue(next);
        onSpy(next);
      }}
    />
  );
}

describe("SegmentedControl", () => {
  it("支持点击切换与箭头/Home/End 键盘导航及首尾循环回绕", async () => {
    const user = userEvent.setup();
    const onSpy = vi.fn();

    render(<ControlledSegmented initial="allow" onSpy={onSpy} />);

    const group = screen.getByRole("radiogroup", { name: "读取文件权限" });
    expect(group).toBeInTheDocument();
    expect(group).toHaveClass("h-8", "bg-control-track", "control-track-inset");

    const allowRadio = screen.getByRole("radio", { name: "允许" });
    const askRadio = screen.getByRole("radio", { name: "询问" });
    const denyRadio = screen.getByRole("radio", { name: "拒绝" });

    expect(allowRadio).toHaveClass("bg-control-active", "control-thumb-raised", "font-medium", "text-fg");
    expect(askRadio).toHaveClass("text-fg-secondary");
    expect(askRadio).not.toHaveClass("control-thumb-raised");

    expect(allowRadio).toHaveAttribute("aria-checked", "true");
    expect(allowRadio).toHaveAttribute("tabindex", "0");
    expect(askRadio).toHaveAttribute("tabindex", "-1");

    await user.click(askRadio);
    expect(onSpy).toHaveBeenCalledWith("ask");
    expect(askRadio).toHaveAttribute("aria-checked", "true");
    expect(askRadio).toHaveAttribute("tabindex", "0");

    askRadio.focus();
    await user.keyboard("{ArrowRight}");
    expect(denyRadio).toHaveFocus();
    expect(onSpy).toHaveBeenLastCalledWith("deny");

    // 末项按 ArrowRight 回绕到首项。
    await user.keyboard("{ArrowRight}");
    expect(allowRadio).toHaveFocus();
    expect(onSpy).toHaveBeenLastCalledWith("allow");

    // 首项按 ArrowLeft 回绕到末项，再按 ArrowUp 返回中间项。
    await user.keyboard("{ArrowLeft}");
    expect(denyRadio).toHaveFocus();
    expect(onSpy).toHaveBeenLastCalledWith("deny");

    await user.keyboard("{ArrowUp}");
    expect(askRadio).toHaveFocus();
    expect(onSpy).toHaveBeenLastCalledWith("ask");

    await user.keyboard("{Home}");
    expect(allowRadio).toHaveFocus();
    expect(onSpy).toHaveBeenLastCalledWith("allow");

    await user.keyboard("{End}");
    expect(denyRadio).toHaveFocus();
    expect(onSpy).toHaveBeenLastCalledWith("deny");

    // 重复点击当前已选中项不触发多余回调。
    onSpy.mockClear();
    await user.click(denyRadio);
    expect(onSpy).not.toHaveBeenCalled();
  });

  it("整组禁用或单项禁用时跳过交互、双方向回绕跳过禁用项并禁止键盘落焦", async () => {
    const user = userEvent.setup();
    const onSpy = vi.fn();

    const { rerender } = render(
      <ControlledSegmented
        initial="allow"
        options={[
          { value: "allow", label: "允许" },
          { value: "ask", label: "询问", disabled: true },
          { value: "deny", label: "拒绝" },
        ]}
        onSpy={onSpy}
      />,
    );

    const allowRadio = screen.getByRole("radio", { name: "允许" });
    const denyRadio = screen.getByRole("radio", { name: "拒绝" });
    allowRadio.focus();
    await user.keyboard("{ArrowRight}");
    expect(denyRadio).toHaveFocus();
    expect(onSpy).toHaveBeenLastCalledWith("deny");

    // 逆向与首尾回绕时同样自动跳过中间的禁用项。
    await user.keyboard("{ArrowLeft}");
    expect(allowRadio).toHaveFocus();
    expect(onSpy).toHaveBeenLastCalledWith("allow");

    await user.keyboard("{ArrowLeft}");
    expect(denyRadio).toHaveFocus();
    expect(onSpy).toHaveBeenLastCalledWith("deny");

    await user.keyboard("{ArrowRight}");
    expect(allowRadio).toHaveFocus();
    expect(onSpy).toHaveBeenLastCalledWith("allow");

    onSpy.mockClear();
    rerender(<ControlledSegmented initial="allow" options={OPTIONS} disabled onSpy={onSpy} />);
    expect(screen.getByRole("radio", { name: "拒绝" })).toBeDisabled();
    await user.click(screen.getByRole("radio", { name: "拒绝" }));
    expect(onSpy).not.toHaveBeenCalled();
  });
});
