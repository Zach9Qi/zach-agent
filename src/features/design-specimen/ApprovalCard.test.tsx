import { render, screen, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { describe, expect, it } from "vitest";

import { ApprovalCard } from "./ApprovalCard";

describe("ApprovalCard", () => {
  it("常规风险渲染三个按钮，从左到右为本会话始终允许、拒绝、仅本次允许，无普通风险琥珀标签且焦点在拒绝", () => {
    render(<ApprovalCard risk="normal" title="请求执行终端命令" detail="cargo test -p agent-core" />);

    const card = screen.getByRole("group", { name: "请求执行终端命令" });
    expect(within(card).queryByText("普通风险")).not.toBeInTheDocument();
    expect(card.querySelector(".text-warning")).toBeNull();
    const buttons = within(card).getAllByRole("button");
    expect(buttons.map((b) => b.textContent)).toEqual(["本会话始终允许", "拒绝", "仅本次允许"]);
    expect(within(card).getByRole("button", { name: "拒绝" })).toHaveFocus();
    expect(within(card).getByRole("button", { name: "仅本次允许" })).toHaveClass("bg-ink");
  });

  it("高危风险不渲染本会话始终允许，焦点仍在拒绝，详情块换警告浅底且不截断", () => {
    render(<ApprovalCard risk="high" title="请求删除工作区外文件" detail="rm -r ../shared/cache" />);

    const card = screen.getByRole("group", { name: "请求删除工作区外文件" });
    expect(within(card).queryByRole("button", { name: "本会话始终允许" })).not.toBeInTheDocument();
    expect(within(card).getByRole("button", { name: "拒绝" })).toHaveFocus();
    expect(within(card).getByText("高风险")).toHaveClass("text-warning");
    expect(card.querySelector("svg.text-warning")).not.toBeNull();
    const detail = within(card).getByText("rm -r ../shared/cache");
    expect(detail.closest("pre")).toHaveClass("bg-warning-soft");
    expect(detail.closest("pre")?.className).not.toMatch(/truncate|line-clamp/);
  });

  it("拒绝后收敛为无边框单行状态，允许后审批卡直接退场", async () => {
    const user = userEvent.setup();
    const { unmount } = render(<ApprovalCard risk="normal" title="请求执行终端命令" detail="cargo test" />);

    await user.click(screen.getByRole("button", { name: "拒绝" }));

    expect(screen.queryAllByRole("button")).toHaveLength(0);
    const statusRow = screen.getByRole("status");
    expect(statusRow).toHaveTextContent("请求执行终端命令");
    expect(statusRow).toHaveTextContent("已拒绝");
    expect(statusRow).not.toHaveClass("border-border-strong");
    expect(statusRow.querySelector("pre")).toBeNull();

    unmount();

    const { container } = render(<ApprovalCard risk="normal" title="请求执行终端命令" detail="cargo test" />);
    await user.click(screen.getByRole("button", { name: "仅本次允许" }));
    expect(container).toBeEmptyDOMElement();
  });

  it("autoFocus 为 false 时不抢焦点，多卡并存时焦点留在调用方指定的那张", () => {
    render(
      <>
        <ApprovalCard risk="high" title="请求删除工作区外的目录" detail="rm -r ../cache" />
        <ApprovalCard risk="normal" title="请求执行终端命令" detail="cargo test" autoFocus={false} />
      </>,
    );

    const high = screen.getByRole("group", { name: "请求删除工作区外的目录" });
    expect(within(high).getByRole("button", { name: "拒绝" })).toHaveFocus();
  });
});
