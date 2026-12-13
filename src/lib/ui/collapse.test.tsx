import { render, screen } from "@testing-library/react";
import { describe, expect, it } from "vitest";

import { Collapse } from "./collapse";

describe("Collapse", () => {
  it("收折时通过 aria-hidden 与 inert 移出无障碍树和 Tab 序列，展开时恢复可交互", () => {
    const { rerender } = render(
      <Collapse open={false} id="c1">
        <button type="button">内部按钮</button>
      </Collapse>,
    );

    const region = document.getElementById("c1");
    expect(region).toHaveAttribute("aria-hidden", "true");
    expect(region).toHaveAttribute("inert");
    expect(screen.queryByRole("button", { name: "内部按钮" })).not.toBeInTheDocument();

    rerender(
      <Collapse open id="c1">
        <button type="button">内部按钮</button>
      </Collapse>,
    );

    expect(region).toHaveAttribute("aria-hidden", "false");
    expect(region).not.toHaveAttribute("inert");
    expect(screen.getByRole("button", { name: "内部按钮" })).toBeInTheDocument();
  });
});
