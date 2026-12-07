import { render, screen } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { describe, expect, it, vi } from "vitest";

import { SegmentedControl, type SegmentedOption } from "./segmented-control";

const OPTIONS: readonly SegmentedOption<"allow" | "ask" | "deny">[] = [
  { value: "allow", label: "允许" },
  { value: "ask", label: "询问" },
  { value: "deny", label: "拒绝" },
];

describe("SegmentedControl", () => {
  it("支持点击切换与箭头/Home/End 键盘导航", async () => {
    const user = userEvent.setup();
    const onValueChange = vi.fn();

    const { rerender } = render(
      <SegmentedControl
        aria-label="读取文件权限"
        value="allow"
        options={OPTIONS}
        onValueChange={onValueChange}
      />,
    );

    const group = screen.getByRole("radiogroup", { name: "读取文件权限" });
    expect(group).toBeInTheDocument();

    const allowRadio = screen.getByRole("radio", { name: "允许" });
    const askRadio = screen.getByRole("radio", { name: "询问" });
    const denyRadio = screen.getByRole("radio", { name: "拒绝" });

    expect(allowRadio).toHaveAttribute("aria-checked", "true");
    expect(allowRadio).toHaveAttribute("tabindex", "0");
    expect(askRadio).toHaveAttribute("tabindex", "-1");

    await user.click(askRadio);
    expect(onValueChange).toHaveBeenCalledWith("ask");

    rerender(
      <SegmentedControl
        aria-label="读取文件权限"
        value="ask"
        options={OPTIONS}
        onValueChange={onValueChange}
      />,
    );

    askRadio.focus();
    await user.keyboard("{ArrowRight}");
    expect(denyRadio).toHaveFocus();
    expect(onValueChange).toHaveBeenLastCalledWith("deny");

    await user.keyboard("{Home}");
    expect(allowRadio).toHaveFocus();
    expect(onValueChange).toHaveBeenLastCalledWith("allow");

    await user.keyboard("{End}");
    expect(denyRadio).toHaveFocus();
    expect(onValueChange).toHaveBeenLastCalledWith("deny");

    // 重复点击当前已选中项不触发多余回调。
    onValueChange.mockClear();
    rerender(
      <SegmentedControl
        aria-label="读取文件权限"
        value="deny"
        options={OPTIONS}
        onValueChange={onValueChange}
      />,
    );
    await user.click(denyRadio);
    expect(onValueChange).not.toHaveBeenCalled();
  });

  it("整组禁用或单项禁用时跳过交互并禁止键盘落焦", async () => {
    const user = userEvent.setup();
    const onValueChange = vi.fn();

    const { rerender } = render(
      <SegmentedControl
        aria-label="权限"
        value="allow"
        options={[
          { value: "allow", label: "允许" },
          { value: "ask", label: "询问", disabled: true },
          { value: "deny", label: "拒绝" },
        ]}
        onValueChange={onValueChange}
      />,
    );

    const allowRadio = screen.getByRole("radio", { name: "允许" });
    const denyRadio = screen.getByRole("radio", { name: "拒绝" });
    allowRadio.focus();
    await user.keyboard("{ArrowRight}");
    expect(denyRadio).toHaveFocus();
    expect(onValueChange).toHaveBeenCalledWith("deny");

    onValueChange.mockClear();
    rerender(
      <SegmentedControl
        aria-label="权限"
        value="allow"
        options={OPTIONS}
        disabled
        onValueChange={onValueChange}
      />,
    );
    expect(screen.getByRole("radio", { name: "拒绝" })).toBeDisabled();
    await user.click(screen.getByRole("radio", { name: "拒绝" }));
    expect(onValueChange).not.toHaveBeenCalled();
  });
});
