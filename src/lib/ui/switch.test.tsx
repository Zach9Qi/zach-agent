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
  it("点击切换选中态，亮/暗滑块圆点均使用 control-knob 且不依赖 on-accent", async () => {
    const user = userEvent.setup();
    const onSpy = vi.fn();

    render(<ControlledSwitch initial={false} onSpy={onSpy} />);

    const toggle = screen.getByRole("switch", { name: "流式用量统计" });
    expect(toggle).toHaveAttribute("aria-checked", "false");

    const track = toggle.firstElementChild as HTMLElement;
    const knob = track.firstElementChild as HTMLElement;
    expect(track).toHaveClass("bg-control-track", "control-track-inset");
    expect(knob).toHaveClass("bg-control-knob", "control-thumb-raised", "translate-x-0");
    expect(knob).not.toHaveClass("bg-on-accent");

    await user.click(toggle);
    expect(onSpy).toHaveBeenCalledWith(true);
    expect(toggle).toHaveAttribute("aria-checked", "true");
    expect(track).toHaveClass("bg-accent");
    expect(track).not.toHaveClass("control-track-inset");
    expect(knob).toHaveClass("bg-control-knob", "control-thumb-raised", "translate-x-4.5");
    expect(knob).not.toHaveClass("bg-on-accent");
  });

  it("支持前置文字标签作为可访问名称，禁用时不响应点击", async () => {
    const user = userEvent.setup();
    const onSpy = vi.fn();

    render(<ControlledSwitch initial label="不限" disabled onSpy={onSpy} />);

    const toggle = screen.getByRole("switch", { name: "不限" });
    expect(toggle).toBeDisabled();
    expect(toggle).toHaveAttribute("aria-checked", "true");

    await user.click(toggle);
    expect(onSpy).not.toHaveBeenCalled();
  });
});
