import { render, screen } from "@testing-library/react";
import { describe, expect, it } from "vitest";

import { Collapse } from "./collapse";

describe("Collapse", () => {
  it("收折时以 aria-hidden 与 inert 将内部控件移出无障碍树和 Tab 序列", () => {
    render(
      <Collapse open={false} id="c1">
        <button type="button">内部按钮</button>
      </Collapse>,
    );

    const region = document.getElementById("c1");
    expect(region).not.toBeNull();
    expect(region).toHaveAttribute("aria-hidden", "true");
    expect(region).toHaveAttribute("inert");
    expect(screen.queryByRole("button", { name: "内部按钮" })).not.toBeInTheDocument();
  });

  it("展开时解除 aria-hidden 与 inert，内部控件恢复可交互", () => {
    render(
      <Collapse open id="c2">
        <button type="button">内部按钮</button>
      </Collapse>,
    );

    const region = document.getElementById("c2");
    expect(region).toHaveAttribute("aria-hidden", "false");
    expect(region).not.toHaveAttribute("inert");
    expect(screen.getByRole("button", { name: "内部按钮" })).toBeInTheDocument();
  });

  it("展开与收折切换时保持单一内部裁剪包装节点并同步无障碍状态", () => {
    const { rerender } = render(
      <Collapse open={false} id="c3">
        <button type="button">切换项</button>
      </Collapse>,
    );

    const region = document.getElementById("c3");
    expect(region?.children).toHaveLength(1);
    expect(region).toHaveAttribute("aria-hidden", "true");
    expect(screen.queryByRole("button", { name: "切换项" })).not.toBeInTheDocument();

    rerender(
      <Collapse open id="c3">
        <button type="button">切换项</button>
      </Collapse>,
    );
    expect(region?.children).toHaveLength(1);
    expect(region).toHaveAttribute("aria-hidden", "false");
    expect(screen.getByRole("button", { name: "切换项" })).toBeInTheDocument();
  });
});
