import { render, screen, within } from "@testing-library/react";
import { describe, expect, it } from "vitest";

import { SettingsGroup, SettingsRow } from "./settings-group";

function renderAppearance() {
  return render(
    <SettingsGroup title="外观">
      <SettingsRow label="主题" description="跟随系统时随 macOS 外观切换" control={(ids) => (
        <select {...ids}>
          <option>跟随系统</option>
          <option>浅色</option>
        </select>
      )} />
      <SettingsRow label="字号" control={(ids) => (
        <select {...ids}>
          <option>13</option>
        </select>
      )} />
      <SettingsRow label="侧栏宽度" control={(ids) => (
        <select {...ids}>
          <option>248</option>
        </select>
      )} />
    </SettingsGroup>,
  );
}

describe("SettingsGroup", () => {
  it("以标题作为 role=group 的可访问名称", () => {
    renderAppearance();

    const group = screen.getByRole("group", { name: "外观" });
    expect(within(group).getByText("外观")).toHaveClass("text-ui", "font-medium", "text-fg-secondary");
  });

  it("行间用 hairline 分隔，首行上方与末行下方没有分隔线", () => {
    renderAppearance();

    const group = screen.getByRole("group", { name: "外观" });
    const rows = ["主题", "字号", "侧栏宽度"].map((name) => screen.getByLabelText(name).closest("[data-settings-row]"));
    const list = rows[0]?.parentElement;
    expect(list).not.toBeNull();
    expect(group).toContainElement(list ?? null);
    expect(rows.every((row) => row?.parentElement === list)).toBe(true);

    // divide-y 只给“非末项”加底边，首行上方与末行下方天然没有线；行自身和容器都不能再带横向边框，
    // 否则会与 divide 叠出首尾分隔线。
    expect(list).toHaveClass("divide-y", "divide-hairline");
    const listBorders = [...(list?.classList ?? [])].filter((c) => /^border-(t|b|y)\b/.test(c));
    expect(listBorders).toEqual([]);
    for (const row of rows) {
      expect(row?.className).not.toMatch(/\bborder/);
    }
  });

  it("分组容器只用一种圆角面，内部不嵌套带边框或阴影的子卡片", () => {
    renderAppearance();

    const list = screen.getByLabelText("主题").closest("[data-settings-row]")?.parentElement;
    expect(list).toHaveClass("rounded-md");
    for (const row of list?.children ?? []) {
      expect(row.className).not.toMatch(/rounded|shadow|bg-surface/);
    }
  });
});

describe("SettingsRow", () => {
  it("标签与表单控件可访问关联，说明成为控件的可访问描述", () => {
    renderAppearance();

    const select = screen.getByRole("combobox", { name: "主题" });
    expect(screen.getByLabelText("主题")).toBe(select);
    expect(select).toHaveAccessibleDescription("跟随系统时随 macOS 外观切换");
  });

  it("没有说明时不给控件挂 aria-describedby", () => {
    renderAppearance();

    expect(screen.getByRole("combobox", { name: "字号" })).not.toHaveAttribute("aria-describedby");
  });

  it("标签与说明居左、控件居右，说明用次级文字色", () => {
    renderAppearance();

    const row = screen.getByLabelText("主题").closest("[data-settings-row]");
    expect(row).toHaveClass("flex", "items-center", "justify-between");
    expect(screen.getByText("主题")).toHaveClass("text-ui", "text-fg");
    expect(screen.getByText("跟随系统时随 macOS 外观切换")).toHaveClass("text-fg-secondary");

    // 文字块在前且可收缩，控件槽在后且不收缩，长说明换行时控件仍贴右。
    const [text, slot] = [...(row?.children ?? [])];
    expect(text).toHaveClass("min-w-0", "flex-1");
    expect(text).toContainElement(screen.getByText("跟随系统时随 macOS 外观切换"));
    expect(slot).toHaveClass("shrink-0");
    expect(slot).toContainElement(screen.getByLabelText("主题"));
  });

  it("按钮控件只取描述时保留自身文字作为名称", () => {
    render(
      <SettingsGroup title="数据">
        <SettingsRow
          label="本地索引"
          description="删除后下次检索时重建"
          control={(ids) => <button type="button" aria-describedby={ids["aria-describedby"]}>清除</button>}
        />
      </SettingsGroup>,
    );

    const button = screen.getByRole("button", { name: "清除" });
    expect(button).toHaveAccessibleDescription("删除后下次检索时重建");
  });
});
