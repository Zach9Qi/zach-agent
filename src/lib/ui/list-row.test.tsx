import { render, screen } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { describe, expect, it, vi } from "vitest";

import { ListRow } from "./list-row";

describe("ListRow", () => {
  it("选中态带 aria-current", () => {
    render(<ListRow selected label="重构插件加载" />);

    const row = screen.getByRole("button", { name: "重构插件加载" });
    expect(row).toHaveAttribute("aria-current", "true");
  });

  it("未选中时不带 aria-current", () => {
    render(<ListRow label="知识库" />);

    const row = screen.getByRole("button", { name: "知识库" });
    expect(row).not.toHaveAttribute("aria-current");
  });

  it("点击触发回调", async () => {
    const onClick = vi.fn();
    render(<ListRow label="一个非常长的会话标题用来验证截断" onClick={onClick} />);

    await userEvent.setup({ delay: null }).click(screen.getByRole("button", { name: "一个非常长的会话标题用来验证截断" }));

    expect(onClick).toHaveBeenCalledOnce();
  });

  it("禁用态置灰不可交互，点击不触发回调", async () => {
    const onClick = vi.fn();
    render(<ListRow disabled label="知识库" hint="后续版本" onClick={onClick} />);

    const row = screen.getByRole("button", { name: /知识库/ });
    expect(row).toBeDisabled();
    expect(screen.getByText("后续版本")).toBeInTheDocument();

    await userEvent.setup({ delay: null }).click(row);
    expect(onClick).not.toHaveBeenCalled();
  });
});
