import { render, screen } from "@testing-library/react";
import { describe, expect, it } from "vitest";

import { Collapse } from "./collapse";

describe("Collapse", () => {
  it("收折时以 0fr 网格行隐藏，并用 aria-hidden 与 inert 移出无障碍树和 Tab 序列", () => {
    render(
      <Collapse open={false} id="c1">
        <button type="button">内部按钮</button>
      </Collapse>,
    );

    const region = document.getElementById("c1");
    expect(region).not.toBeNull();
    expect(region).toHaveAttribute("aria-hidden", "true");
    expect(region).toHaveAttribute("inert");
    expect(region).toHaveClass("grid", "grid-rows-[0fr]", "duration-180", "ease-apple");
    expect(screen.queryByRole("button", { name: "内部按钮" })).not.toBeInTheDocument();
  });

  it("展开时切为 1fr，内容可交互，且不引入外框或阴影", () => {
    render(
      <Collapse open id="c2">
        <button type="button">内部按钮</button>
      </Collapse>,
    );

    const region = document.getElementById("c2");
    expect(region).toHaveAttribute("aria-hidden", "false");
    expect(region).not.toHaveAttribute("inert");
    expect(region).toHaveClass("grid-rows-[1fr]");
    expect(region?.className).not.toMatch(/shadow|border/);
    expect(screen.getByRole("button", { name: "内部按钮" })).toBeInTheDocument();
  });

  it("裁剪层是定位上下文：收折内容里的 absolute 后代（如 sr-only 标签）同样被裁剪，不撑大外层滚动区", () => {
    render(
      <Collapse open={false} id="c3">
        <span className="sr-only">↑</span>
      </Collapse>,
    );

    const clip = document.getElementById("c3")?.firstElementChild;
    expect(clip).toHaveClass("min-h-0", "overflow-hidden", "relative");
  });
});
