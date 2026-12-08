import { render, screen } from "@testing-library/react";
import { describe, expect, it } from "vitest";

import { CONTROL_WIDTH_CLASS } from "./control-width";
import { Select } from "./select";
import { FieldCluster, TextField } from "./text-field";

function classTokens(el: HTMLElement) {
  return el.className.split(/\s+/);
}

describe("行内控件宽度阶梯", () => {
  it("TextField 默认取 field 档，与 Select 触发器同宽", () => {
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
      expect(classTokens(el)).toEqual(expect.arrayContaining(CONTROL_WIDTH_CLASS.field.split(" ")));
    }
  });

  it("compact 与 fill 档只挂各自宽度类，不残留 field 宽度", () => {
    render(
      <>
        <TextField aria-label="步数" width="compact" inputMode="numeric" />
        <TextField aria-label="模型" width="fill" mono />
      </>,
    );
    const compact = screen.getByRole("textbox", { name: "步数" });
    const fill = screen.getByRole("textbox", { name: "模型" });
    expect(compact).toHaveAttribute("data-control-width", "compact");
    expect(classTokens(compact)).toEqual(expect.arrayContaining(["w-24", "tabular-nums", "text-ui"]));
    expect(classTokens(compact)).not.toContain("w-60");
    expect(fill).toHaveAttribute("data-control-width", "fill");
    expect(classTokens(fill)).toEqual(expect.arrayContaining(["min-w-0", "flex-1", "font-mono", "text-meta"]));
    expect(classTokens(fill)).not.toContain("w-60");
  });

  it("FieldCluster 整体占一个 field 宽度", () => {
    render(
      <FieldCluster>
        <TextField aria-label="模型 ID" width="fill" />
      </FieldCluster>,
    );
    const cluster = screen.getByRole("textbox", { name: "模型 ID" }).parentElement;
    expect(cluster).toHaveAttribute("data-control-width", "field");
    expect(classTokens(cluster as HTMLElement)).toEqual(
      expect.arrayContaining(CONTROL_WIDTH_CLASS.field.split(" ")),
    );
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
