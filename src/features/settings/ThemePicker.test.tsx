import { render, screen } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { useState } from "react";
import { describe, expect, it, vi } from "vitest";

import type { ThemePreference } from "@/lib/theme";

import { ThemePicker } from "./ThemePicker";

function ControlledThemePicker({
  initial = "light",
  onSpy,
}: {
  initial?: ThemePreference;
  onSpy: (next: ThemePreference) => void;
}) {
  const [theme, setTheme] = useState<ThemePreference>(initial);
  return (
    <ThemePicker
      value={theme}
      onChange={(next) => {
        setTheme(next);
        onSpy(next);
      }}
    />
  );
}

describe("ThemePicker 外观微型预览选择卡", () => {
  it("支持受控漫游 tabIndex、ArrowRight/ArrowLeft/ArrowDown/ArrowUp 回绕、Home/End 导航及重复点击防重入", async () => {
    const user = userEvent.setup({ delay: null });
    const onSpy = vi.fn();

    render(<ControlledThemePicker initial="light" onSpy={onSpy} />);

    const light = screen.getByRole("radio", { name: "浅色" });
    const dark = screen.getByRole("radio", { name: "深色" });
    const system = screen.getByRole("radio", { name: "跟随系统" });

    expect(light).toHaveAttribute("aria-checked", "true");
    expect(light).toHaveAttribute("tabindex", "0");
    expect(dark).toHaveAttribute("tabindex", "-1");
    expect(system).toHaveAttribute("tabindex", "-1");

    // 重复点击当前已选中项不触发 onChange。
    await user.click(light);
    expect(onSpy).not.toHaveBeenCalled();

    // ArrowRight 依次步进并从末项回绕到首项。
    light.focus();
    await user.keyboard("{ArrowRight}");
    expect(dark).toHaveFocus();
    expect(dark).toHaveAttribute("aria-checked", "true");
    expect(dark).toHaveAttribute("tabindex", "0");
    expect(light).toHaveAttribute("tabindex", "-1");
    expect(onSpy).toHaveBeenLastCalledWith("dark");

    await user.keyboard("{ArrowDown}");
    expect(system).toHaveFocus();
    expect(system).toHaveAttribute("aria-checked", "true");
    expect(onSpy).toHaveBeenLastCalledWith("system");

    await user.keyboard("{ArrowRight}");
    expect(light).toHaveFocus();
    expect(light).toHaveAttribute("aria-checked", "true");
    expect(onSpy).toHaveBeenLastCalledWith("light");

    // 首项按 ArrowLeft 回绕至末项，再按 ArrowUp 返回中间项。
    await user.keyboard("{ArrowLeft}");
    expect(system).toHaveFocus();
    expect(system).toHaveAttribute("aria-checked", "true");
    expect(onSpy).toHaveBeenLastCalledWith("system");

    await user.keyboard("{ArrowUp}");
    expect(dark).toHaveFocus();
    expect(dark).toHaveAttribute("aria-checked", "true");
    expect(onSpy).toHaveBeenLastCalledWith("dark");

    // Home / End 跳转首尾。
    await user.keyboard("{Home}");
    expect(light).toHaveFocus();
    expect(light).toHaveAttribute("aria-checked", "true");
    expect(onSpy).toHaveBeenLastCalledWith("light");

    await user.keyboard("{End}");
    expect(system).toHaveFocus();
    expect(system).toHaveAttribute("aria-checked", "true");
    expect(onSpy).toHaveBeenLastCalledWith("system");
  });
});
