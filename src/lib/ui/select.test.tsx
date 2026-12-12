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
    const user = userEvent.setup({ delay: null });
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
    expect(listbox).toHaveAccessibleName("主题外观");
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
    const user = userEvent.setup({ delay: null });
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

    // 当前在 system，按 ArrowDown 应跳过 disabled 的 light 直接落到 dark，同时更新 aria-activedescendant。
    await user.keyboard("{ArrowDown}");
    const darkOption = within(listbox).getByRole("option", { name: "深色" });
    expect(trigger).toHaveAttribute("aria-activedescendant", darkOption.id);
    await user.keyboard(" ");
    expect(onChange).toHaveBeenCalledWith("dark");
    expect(screen.queryByRole("listbox")).not.toBeInTheDocument();
    expect(trigger).toHaveFocus();

    // 再次打开后 Home 跳回第一项 system，Enter 确认。
    await user.keyboard(" ");
    await user.keyboard("{Home}");
    const systemOption = within(screen.getByRole("listbox")).getByRole("option", {
      name: "跟随系统",
    });
    expect(trigger).toHaveAttribute("aria-activedescendant", systemOption.id);
    await user.keyboard("{Enter}");
    expect(onChange).toHaveBeenLastCalledWith("system");

    await user.keyboard("{ArrowUp}");
    await user.keyboard("{End}");
    await user.keyboard("{Enter}");
    expect(onChange).toHaveBeenLastCalledWith("dark");

    // 展开态按 Tab 关闭弹层，避免挡住后续焦点。
    await user.keyboard("{ArrowDown}");
    expect(screen.getByRole("listbox")).toBeInTheDocument();
    await user.keyboard("{Tab}");
    expect(screen.queryByRole("listbox")).not.toBeInTheDocument();
  });

  it("按 Escape 关闭弹层、阻断向全局监听器冒泡并归还焦点；点击外部自动关闭", async () => {
    const user = userEvent.setup({ delay: null });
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
    const user = userEvent.setup({ delay: null });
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

  it("展开态切为禁用时同步收起，解除禁用后不意外自动重弹", async () => {
    const user = userEvent.setup({ delay: null });
    const { rerender } = render(
      <Select
        aria-label="动态禁用"
        value="system"
        options={THEME_OPTIONS}
        onValueChange={vi.fn()}
      />,
    );

    const trigger = screen.getByRole("combobox", { name: "动态禁用" });
    await user.click(trigger);
    expect(screen.getByRole("listbox")).toBeInTheDocument();

    rerender(
      <Select
        aria-label="动态禁用"
        value="system"
        disabled
        options={THEME_OPTIONS}
        onValueChange={vi.fn()}
      />,
    );
    expect(screen.queryByRole("listbox")).not.toBeInTheDocument();

    rerender(
      <Select
        aria-label="动态禁用"
        value="system"
        disabled={false}
        options={THEME_OPTIONS}
        onValueChange={vi.fn()}
      />,
    );
    expect(screen.queryByRole("listbox")).not.toBeInTheDocument();
  });

  it("视口底部不足时向上展开、右半区右对齐触发器，且列表内滚动不关、触发器滚出视口自动关闭", async () => {
    const user = userEvent.setup({ delay: null });
    const origInnerWidth = window.innerWidth;
    const origInnerHeight = window.innerHeight;
    Object.defineProperty(window, "innerWidth", { value: 800, configurable: true });
    Object.defineProperty(window, "innerHeight", { value: 600, configurable: true });

    try {
      render(
        <Select
          aria-label="视口定位"
          value="system"
          options={THEME_OPTIONS}
          onValueChange={vi.fn()}
        />,
      );
      const trigger = screen.getByRole("combobox", { name: "视口定位" });

      // 触发器位于右半区底部：应向上展开（bottom 定位）并右对齐（720 - 120 = 600）。
      let currentRect = new DOMRect(640, 540, 80, 32);
      vi.spyOn(trigger, "getBoundingClientRect").mockImplementation(() => currentRect);

      await user.click(trigger);
      const listbox = screen.getByRole("listbox", { name: "视口定位" });
      expect(listbox.style.bottom).toBe("64px");
      expect(listbox.style.top).toBe("");
      expect(listbox.style.left).toBe("600px");

      // 列表内部滚动不应关闭弹层。
      fireEvent.scroll(listbox);
      expect(screen.getByRole("listbox")).toBeInTheDocument();

      // 触发器随外部容器滚出视口上方时自动关闭弹层。
      currentRect = new DOMRect(640, -50, 80, 32);
      fireEvent.scroll(window);
      expect(screen.queryByRole("listbox")).not.toBeInTheDocument();

      // 触发器靠近左边缘顶部：向下展开（top 定位）且 left 不小于 8px 安全距。
      currentRect = new DOMRect(2, 40, 80, 32);
      await user.click(trigger);
      const downListbox = screen.getByRole("listbox", { name: "视口定位" });
      expect(downListbox.style.top).toBe("76px");
      expect(downListbox.style.bottom).toBe("");
      expect(downListbox.style.left).toBe("8px");
    } finally {
      Object.defineProperty(window, "innerWidth", { value: origInnerWidth, configurable: true });
      Object.defineProperty(window, "innerHeight", { value: origInnerHeight, configurable: true });
    }
  });

  it("支持选项前置图标并在触发器与弹层渲染，allowReselect 开启时重选当前项也触发回调", async () => {
    const user = userEvent.setup({ delay: null });
    const onDefaultChange = vi.fn();
    const onReselectChange = vi.fn();
    const iconOptions: readonly SelectOption<"auto" | "pwsh">[] = [
      { value: "auto", label: "自动", icon: <svg data-testid="icon-auto" aria-hidden="true" /> },
      { value: "pwsh", label: "PowerShell 7", icon: <svg data-testid="icon-pwsh" aria-hidden="true" /> },
    ];

    const { rerender } = render(
      <Select
        aria-label="终端"
        value="auto"
        options={iconOptions}
        onValueChange={onDefaultChange}
      />,
    );

    const trigger = screen.getByRole("combobox", { name: "终端" });
    expect(within(trigger).getByTestId("icon-auto")).toBeInTheDocument();

    await user.click(trigger);
    const listbox = screen.getByRole("listbox", { name: "终端" });
    const autoOpt = within(listbox).getByRole("option", { name: "自动" });
    const pwshOpt = within(listbox).getByRole("option", { name: "PowerShell 7" });
    expect(within(autoOpt).getByTestId("icon-auto")).toBeInTheDocument();
    expect(within(pwshOpt).getByTestId("icon-pwsh")).toBeInTheDocument();

    // 默认 allowReselect=false：点击当前已选项不重复回调。
    await user.click(autoOpt);
    expect(onDefaultChange).not.toHaveBeenCalled();

    // allowReselect=true：点击当前显示值仍触发回调。
    rerender(
      <Select
        aria-label="终端"
        value="auto"
        allowReselect
        options={iconOptions}
        onValueChange={onReselectChange}
      />,
    );
    await user.click(trigger);
    await user.click(within(screen.getByRole("listbox")).getByRole("option", { name: "自动" }));
    expect(onReselectChange).toHaveBeenCalledWith("auto");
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
