import { render, screen } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { describe, expect, it, vi } from "vitest";

import { ListRow } from "./list-row";

describe("ListRow", () => {
  it("选中态采用抬升卡面与 aria-current，不加彩色左竖条", () => {
    render(<ListRow selected label="重构插件加载" />);

    const row = screen.getByRole("button", { name: "重构插件加载" });
    expect(row).toHaveAttribute("aria-current", "true");
    expect(row).toHaveClass("bg-surface-raised", "text-fg", "font-medium", "shadow-card");
    // 焦点环本来就该用 accent，只检查常态与选中态的类，确保不出现彩色左竖条或整行染底。
    const stateClasses = [...row.classList].filter((c) => !c.startsWith("focus-visible:"));
    expect(stateClasses.join(" ")).not.toMatch(/border-l|accent/);
  });

  it("未选中时用次级文字色与悬停填充，不带 aria-current", () => {
    render(<ListRow label="知识库" />);

    const row = screen.getByRole("button", { name: "知识库" });
    expect(row).not.toHaveAttribute("aria-current");
    expect(row).toHaveClass("text-fg-secondary", "hover:bg-fill-hover");
    expect(row).not.toHaveClass("bg-surface-raised");
  });

  it("长标题单行截断，点击触发回调", async () => {
    const onClick = vi.fn();
    render(<ListRow label="一个非常长的会话标题用来验证截断" onClick={onClick} />);

    await userEvent.click(screen.getByRole("button", { name: "一个非常长的会话标题用来验证截断" }));

    expect(onClick).toHaveBeenCalledOnce();
    expect(screen.getByText("一个非常长的会话标题用来验证截断")).toHaveClass("truncate");
  });

  it("禁用态具备不可交互与三级文字色语义类，且点击不触发回调", async () => {
    const onClick = vi.fn();
    render(<ListRow disabled label="知识库" hint="后续版本" onClick={onClick} />);

    const row = screen.getByRole("button", { name: /知识库/ });
    expect(row).toBeDisabled();
    expect(row).toHaveClass("disabled:pointer-events-none", "disabled:text-fg-tertiary");
    expect(screen.getByText("后续版本")).toHaveClass("text-meta", "text-fg-tertiary");

    await userEvent.click(row);
    expect(onClick).not.toHaveBeenCalled();
  });
});
