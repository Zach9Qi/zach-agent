import { render, screen } from "@testing-library/react";
import { describe, expect, it } from "vitest";

import { Button } from "./button";

describe("Button", () => {
  it("默认是 type=button，放进表单里点击不会意外提交", () => {
    render(
      <form>
        <Button>最小化</Button>
      </form>,
    );

    expect(screen.getByRole("button", { name: "最小化" })).toHaveAttribute("type", "button");
  });

  it("调用方显式传入 type=submit 时保留调用方的值", () => {
    render(<Button type="submit">提交</Button>);

    expect(screen.getByRole("button", { name: "提交" })).toHaveAttribute("type", "submit");
  });

  it("asChild 时不给子元素强加 type 属性", () => {
    render(
      <Button asChild>
        <a href="#docs">文档</a>
      </Button>,
    );

    expect(screen.getByRole("link", { name: "文档" })).not.toHaveAttribute("type");
  });
});
