import { render, screen } from "@testing-library/react";
import { describe, expect, it } from "vitest";

import { CONTROL_WIDTH_CLASS } from "./control-width";
import { Select } from "./select";
import { FieldCluster, TextField } from "./text-field";

describe("行内控件宽度阶梯", () => {
  it("TextField 默认取 field 档，与 Select 触发器共用 field 语义阶梯（实际像素宽度由 E2E 守卫）", () => {
    render(
      <>
        <TextField aria-label="名称" />
        <Select aria-label="服务商" value="a" options={[{ value: "a", label: "A" }]} onValueChange={() => {}} />
      </>,
    );
    const field = screen.getByRole("textbox", { name: "名称" });
    const select = screen.getByRole("combobox", { name: "服务商" });
    for (const el of [field, select]) {
      expect(el).toHaveAttribute("data-control-width", "field");
    }
  });

  it("compact 与 fill 档正确输出各自 data-control-width 与语义属性", () => {
    render(
      <>
        <TextField aria-label="步数" width="compact" inputMode="numeric" />
        <TextField aria-label="模型" width="fill" mono />
      </>,
    );
    const compact = screen.getByRole("textbox", { name: "步数" });
    const fill = screen.getByRole("textbox", { name: "模型" });
    expect(compact).toHaveAttribute("data-control-width", "compact");
    expect(compact).toHaveAttribute("inputmode", "numeric");
    expect(fill).toHaveAttribute("data-control-width", "fill");
  });

  it("FieldCluster 整体声明 field 宽度档位", () => {
    render(
      <FieldCluster>
        <TextField aria-label="模型 ID" width="fill" />
      </FieldCluster>,
    );
    const cluster = screen.getByRole("textbox", { name: "模型 ID" }).parentElement;
    expect(cluster).toHaveAttribute("data-control-width", "field");
  });

  it("CONTROL_WIDTH_CLASS.fill 同时声明 w-full、min-w-0 与 flex-1，兼容 flex 与块级/网格容器（H-063）", () => {
    const tokens = CONTROL_WIDTH_CLASS.fill.split(/\s+/).filter(Boolean);
    expect(tokens).toEqual(expect.arrayContaining(["w-full", "min-w-0", "flex-1"]));
  });

  it("TextField 透传原生属性，type 缺省为 text", () => {
    render(<TextField aria-label="密钥" type="password" placeholder="输入 API 密钥" disabled />);
    const input = screen.getByPlaceholderText("输入 API 密钥");
    expect(input).toHaveAttribute("type", "password");
    expect(input).toBeDisabled();
    render(<TextField aria-label="默认" />);
    expect(screen.getByRole("textbox", { name: "默认" })).toHaveAttribute("type", "text");
  });
});
