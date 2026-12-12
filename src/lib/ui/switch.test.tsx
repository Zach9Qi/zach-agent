import { render, screen } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { useState } from "react";
import { describe, expect, it, vi } from "vitest";

import { Switch } from "./switch";

function ControlledSwitch({
  initial = false,
  label,
  disabled = false,
  onSpy,
}: {
  initial?: boolean;
  label?: string;
  disabled?: boolean;
  onSpy: (checked: boolean) => void;
}) {
  const [checked, setChecked] = useState(initial);
  return (
    <Switch
      checked={checked}
      disabled={disabled}
      {...(label ? { label } : { "aria-label": "流式用量统计" })}
      onCheckedChange={(next) => {
        setChecked(next);
        onSpy(next);
      }}
    />
  );
}

describe("Switch 二元开关原语", () => {
  it("点击切换选中态并回调受控值", async () => {
    const user = userEvent.setup({ delay: null });
    const onSpy = vi.fn();

    render(<ControlledSwitch initial={false} onSpy={onSpy} />);

    const toggle = screen.getByRole("switch", { name: "流式用量统计" });
    expect(toggle).toHaveAttribute("aria-checked", "false");

    await user.click(toggle);
    expect(onSpy).toHaveBeenCalledWith(true);
    expect(toggle).toHaveAttribute("aria-checked", "true");
  });

  it("支持前置文字标签作为可访问名称，禁用时不响应点击", async () => {
    const user = userEvent.setup({ delay: null });
    const onSpy = vi.fn();

    render(<ControlledSwitch initial label="不限" disabled onSpy={onSpy} />);

    const toggle = screen.getByRole("switch", { name: "不限" });
    expect(toggle).toBeDisabled();
    expect(toggle).toHaveAttribute("aria-checked", "true");

    await user.click(toggle);
    expect(onSpy).not.toHaveBeenCalled();
  });
});
