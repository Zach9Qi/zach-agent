import { render, screen, within } from "@testing-library/react";
import { describe, expect, it } from "vitest";

import { Select } from "./select";
import { SettingsGroup, SettingsRow } from "./settings-group";

const noop = () => {};

function renderAppearance() {
  return render(
    <SettingsGroup title="外观">
      <SettingsRow label="主题" description="跟随系统时随 macOS 外观切换" control={(ids) => (
        <Select
          {...ids}
          value="system"
          options={[
            { value: "system", label: "跟随系统" },
            { value: "light", label: "浅色" },
          ]}
          onValueChange={noop}
        />
      )} />
      <SettingsRow label="字号" control={(ids) => (
        <Select {...ids} value="13" options={[{ value: "13", label: "13" }]} onValueChange={noop} />
      )} />
      <SettingsRow label="侧栏宽度" control={(ids) => (
        <Select {...ids} value="248" options={[{ value: "248", label: "248" }]} onValueChange={noop} />
      )} />
    </SettingsGroup>,
  );
}

describe("SettingsGroup", () => {
  it("以标题作为 role=group 的可访问名称", () => {
    renderAppearance();

    const group = screen.getByRole("group", { name: "外观" });
    expect(within(group).getByText("外观")).toHaveClass("text-meta", "font-medium", "text-fg-secondary");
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

  it("标签与说明遇到无断点长串时换行，不溢出盖住控件", () => {
    renderAppearance();

    expect(screen.getByText("主题")).toHaveClass("break-words");
    expect(screen.getByText("跟随系统时随 macOS 外观切换")).toHaveClass("break-words");
  });

  it("表单行的 label for 指向控件本身，不留悬空引用", () => {
    renderAppearance();

    const select = screen.getByRole("combobox", { name: "主题" });
    expect(screen.getByText("主题").closest("label")).toHaveAttribute("for", select.id);
  });

  it("按钮行保留按钮自身文字作名称，行标签与说明一起成为可访问描述", () => {
    render(
      <SettingsGroup title="数据">
        <SettingsRow
          kind="action"
          label="本地索引"
          description="删除后下次检索时重建"
          control={(ids) => <button type="button" {...ids}>清除</button>}
        />
        <SettingsRow kind="action" label="审计日志" control={(ids) => <button type="button" {...ids}>清除</button>} />
      </SettingsGroup>,
    );

    const [index, audit] = screen.getAllByRole("button", { name: "清除" });
    // 两个同名“清除”只能靠描述区分，所以行标签必须进描述；无说明的行也要读得到标签。
    expect(index).toHaveAccessibleDescription("本地索引 删除后下次检索时重建");
    expect(audit).toHaveAccessibleDescription("审计日志");
    expect(index).not.toHaveAttribute("id");
    // 按钮行没有可关联的表单控件，标签不能渲染成带悬空 for 的 label。
    expect(screen.getByText("本地索引").closest("label")).toBeNull();
  });

  it("支持分组标题右侧 action 插槽与行左侧 icon 插槽且保持两列结构", () => {
    render(
      <SettingsGroup title="权限" action={<button type="button">添加</button>}>
        <SettingsRow
          label="读取文件"
          icon={<svg data-testid="row-icon" aria-hidden />}
          control={(ids) => <input type="checkbox" {...ids} />}
        />
      </SettingsGroup>,
    );

    const group = screen.getByRole("group", { name: "权限" });
    expect(group).toContainElement(screen.getByRole("button", { name: "添加" }));
    expect(screen.getByTestId("row-icon")).toBeInTheDocument();
    const row = screen.getByLabelText("读取文件").closest("[data-settings-row]");
    expect(row?.children).toHaveLength(2);
  });
});
