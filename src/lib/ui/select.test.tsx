import { fireEvent, render, screen, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { useState } from "react";
import { describe, expect, it, vi } from "vitest";

import { Select, type SelectOption } from "./select";

const PRODUCTION_TSX_SOURCES = import.meta.glob<string>(
  ["/src/app/**/*.tsx", "/src/features/**/*.tsx", "/src/lib/ui/**/*.tsx", "!/src/**/*.test.tsx"],
  { query: "?raw", import: "default", eager: true },
);

const THEME_OPTIONS: readonly SelectOption<"system" | "light" | "dark">[] = [
  { value: "system", label: "跟随系统" },
  { value: "light", label: "浅色" },
  { value: "dark", label: "深色" },
];

function ControlledSelect({
  initial = "system",
  options = THEME_OPTIONS,
  disabled = false,
  onChange,
}: {
  initial?: "system" | "light" | "dark";
  options?: readonly SelectOption<"system" | "light" | "dark">[];
  disabled?: boolean;
  onChange?: (next: "system" | "light" | "dark") => void;
}) {
  const [value, setValue] = useState<"system" | "light" | "dark">(initial);
  return (
    <div>
      <label htmlFor="theme-select">主题外观</label>
      <p id="theme-desc">选择界面配色方案</p>
      <Select
        id="theme-select"
        aria-describedby="theme-desc"
        value={value}
        disabled={disabled}
        options={options}
        onValueChange={(next) => {
          setValue(next);
          onChange?.(next);
        }}
      />
    </div>
  );
}

describe("Select 自定义下拉选择原语", () => {
  it("与外部 label 关联，点击展开经 Portal 渲染的 listbox，选中项触发回调并归还焦点", async () => {
    const user = userEvent.setup();
    const onChange = vi.fn();
    render(<ControlledSelect onChange={onChange} />);

    const trigger = screen.getByLabelText("主题外观");
    expect(trigger).toHaveAttribute("role", "combobox");
    expect(trigger).toHaveAttribute("aria-expanded", "false");
    expect(trigger).toHaveAttribute("aria-describedby", "theme-desc");
    expect(trigger).toHaveTextContent("跟随系统");

    await user.click(trigger);
    expect(trigger).toHaveAttribute("aria-expanded", "true");

    const listbox = screen.getByRole("listbox");
    expect(listbox.parentElement).toBe(document.body);
    expect(within(listbox).getByRole("option", { name: "跟随系统" })).toHaveAttribute(
      "aria-selected",
      "true",
    );

    await user.click(within(listbox).getByRole("option", { name: "深色" }));
    expect(onChange).toHaveBeenCalledWith("dark");
    expect(screen.queryByRole("listbox")).not.toBeInTheDocument();
    expect(trigger).toHaveTextContent("深色");
    expect(trigger).toHaveAttribute("aria-expanded", "false");
    expect(trigger).toHaveFocus();
  });

  it("支持键盘 ArrowDown/ArrowUp/Home/End/Enter 导航并自动跳过禁用项", async () => {
    const user = userEvent.setup();
    const onChange = vi.fn();
    const optionsWithDisabled: readonly SelectOption<"system" | "light" | "dark">[] = [
      { value: "system", label: "跟随系统" },
      { value: "light", label: "浅色", disabled: true },
      { value: "dark", label: "深色" },
    ];
    render(<ControlledSelect options={optionsWithDisabled} onChange={onChange} />);

    const trigger = screen.getByLabelText("主题外观");
    trigger.focus();

    await user.keyboard("{ArrowDown}");
    const listbox = screen.getByRole("listbox");
    expect(within(listbox).getByRole("option", { name: "浅色" })).toHaveAttribute(
      "aria-disabled",
      "true",
    );

    // 当前在 system，按 ArrowDown 应跳过 disabled 的 light 直接落到 dark。
    await user.keyboard("{ArrowDown}");
    await user.keyboard("{Enter}");
    expect(onChange).toHaveBeenCalledWith("dark");
    expect(screen.queryByRole("listbox")).not.toBeInTheDocument();
    expect(trigger).toHaveFocus();

    // 再次打开后 Home 跳回第一项 system，End 跳到最后一项 dark。
    await user.keyboard(" ");
    await user.keyboard("{Home}");
    await user.keyboard("{Enter}");
    expect(onChange).toHaveBeenLastCalledWith("system");

    await user.keyboard("{ArrowUp}");
    await user.keyboard("{End}");
    await user.keyboard("{Enter}");
    expect(onChange).toHaveBeenLastCalledWith("dark");
  });

  it("按 Escape 关闭弹层、阻断向全局监听器冒泡并归还焦点；点击外部自动关闭", async () => {
    const user = userEvent.setup();
    const windowEsc = vi.fn();
    window.addEventListener("keydown", windowEsc);
    try {
      render(
        <div>
          <ControlledSelect />
          <button type="button">外部区域</button>
        </div>,
      );

      const trigger = screen.getByLabelText("主题外观");
      await user.click(trigger);
      expect(screen.getByRole("listbox")).toBeInTheDocument();

      await user.keyboard("{Escape}");
      expect(screen.queryByRole("listbox")).not.toBeInTheDocument();
      expect(trigger).toHaveFocus();
      expect(windowEsc).not.toHaveBeenCalled();

      // 点击外部区域关闭。
      await user.click(trigger);
      expect(screen.getByRole("listbox")).toBeInTheDocument();
      fireEvent.pointerDown(screen.getByRole("button", { name: "外部区域" }));
      expect(screen.queryByRole("listbox")).not.toBeInTheDocument();
    } finally {
      window.removeEventListener("keydown", windowEsc);
    }
  });

  it("禁用态无法展开；空值匹配时展示 placeholder", async () => {
    const user = userEvent.setup();
    render(
      <>
        <ControlledSelect disabled />
        <Select
          aria-label="未选演示"
          value=""
          placeholder="请选择一项"
          options={[{ value: "a", label: "选项 A" }]}
          onValueChange={vi.fn()}
        />
      </>,
    );

    const disabledTrigger = screen.getByLabelText("主题外观");
    expect(disabledTrigger).toBeDisabled();
    await user.click(disabledTrigger);
    expect(screen.queryByRole("listbox")).not.toBeInTheDocument();

    const emptyTrigger = screen.getByLabelText("未选演示");
    expect(emptyTrigger).toHaveTextContent("请选择一项");
  });

  it("全站业务与样板组件源码不再使用原生 <select> 元素", () => {
    const entries = Object.entries(PRODUCTION_TSX_SOURCES);
    expect(entries.length).toBeGreaterThan(0);
    const offending = entries
      .filter(([, content]) => /<select\b/.test(content))
      .map(([file]) => file);
    expect(offending).toEqual([]);
  });
});
