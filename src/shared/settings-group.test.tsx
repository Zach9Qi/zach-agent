import { render, screen, within } from "@testing-library/react";
import { describe, expect, it } from "vitest";

import { Select } from "@/lib/ui/select";
import { SettingsGroup, SettingsRow } from "./settings-group";

const noop = () => {};

describe("SettingsGroup 与 SettingsRow 无障碍关联", () => {
  it("分组以标题作为可访问名称，表单行关联 label 与 description，且无说明时不挂 aria-describedby", () => {
    render(
      <SettingsGroup title="外观" action={<button type="button">重置</button>}>
        <SettingsRow
          label="主题"
          description="跟随系统外观切换"
          icon={<svg data-testid="row-icon" aria-hidden />}
          control={(ids) => (
            <Select
              {...ids}
              value="system"
              options={[{ value: "system", label: "跟随系统" }]}
              onValueChange={noop}
            />
          )}
        />
        <SettingsRow
          label="字号"
          control={(ids) => (
            <Select {...ids} value="13" options={[{ value: "13", label: "13" }]} onValueChange={noop} />
          )}
        />
      </SettingsGroup>,
    );

    const group = screen.getByRole("group", { name: "外观" });
    expect(group).toContainElement(screen.getByRole("button", { name: "重置" }));
    expect(screen.getByTestId("row-icon")).toBeInTheDocument();

    const themeSelect = screen.getByRole("combobox", { name: "主题" });
    expect(screen.getByLabelText("主题")).toBe(themeSelect);
    expect(themeSelect).toHaveAccessibleDescription("跟随系统外观切换");
    expect(screen.getByText("主题").closest("label")).toHaveAttribute("for", themeSelect.id);
    expect(screen.getByRole("combobox", { name: "字号" })).not.toHaveAttribute("aria-describedby");
  });

  it("按钮行保留按钮自身名称，将行标签与说明拼入可访问描述且不留悬空 label", () => {
    render(
      <SettingsGroup title="数据">
        <SettingsRow
          kind="action"
          label="本地索引"
          description="删除后下次检索时重建"
          control={(ids) => <button type="button" {...ids}>清除</button>}
        />
        <SettingsRow
          kind="action"
          label="审计日志"
          control={(ids) => <button type="button" {...ids}>清除</button>}
        />
      </SettingsGroup>,
    );

    const [index, audit] = screen.getAllByRole("button", { name: "清除" });
    expect(index).toHaveAccessibleDescription("本地索引 删除后下次检索时重建");
    expect(audit).toHaveAccessibleDescription("审计日志");
    expect(index).not.toHaveAttribute("id");
    expect(within(screen.getByRole("group", { name: "数据" })).getByText("本地索引").closest("label")).toBeNull();
  });
});
