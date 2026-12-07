import { render, screen, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { describe, expect, it, vi } from "vitest";

import type { ApprovalCardItem } from "@/types/ui-chat";

import { ApprovalCard } from "./ApprovalCard";

function makeItem(overrides?: Partial<ApprovalCardItem>): ApprovalCardItem {
  return {
    sessionId: "sess-1",
    runId: "run-1",
    stepIndex: 0,
    toolUseId: "tu-1",
    toolName: "terminal_exec",
    arguments: { command: "git status --short" },
    reason: "终端命令需人工确认",
    riskLevel: "medium",
    status: "pending",
    ...overrides,
  };
}

describe("ApprovalCard 流内审批卡行为、焦点与高低风险约束", () => {
  it("普通风险卡默认焦点落在拒绝按钮，展示三按钮与完整命令详情", async () => {
    const onResolve = vi.fn();
    const item = makeItem({
      arguments: {
        command: "cargo test --workspace --all-targets -- --nocapture",
        cwd: "/repo/zach-agent",
      },
    });
    render(<ApprovalCard item={item} autoFocus onResolve={onResolve} />);

    const card = screen.getByRole("group", { name: "请求执行终端命令" });
    expect(within(card).getByText("普通风险")).toBeInTheDocument();
    expect(within(card).getByText("终端命令需人工确认")).toBeInTheDocument();

    const detail = card.querySelector("pre");
    expect(detail).toHaveClass("bg-surface-subtle");
    expect(detail).not.toHaveClass("bg-warning-soft");
    expect(detail).toHaveTextContent("cwd: /repo/zach-agent");
    expect(detail).toHaveTextContent("cargo test --workspace --all-targets -- --nocapture");

    const alwaysBtn = within(card).getByRole("button", { name: "始终允许" });
    const denyBtn = within(card).getByRole("button", { name: "拒绝" });
    const onceBtn = within(card).getByRole("button", { name: "仅本次允许" });
    expect(denyBtn).toHaveFocus();

    await userEvent.click(alwaysBtn);
    expect(onResolve).toHaveBeenLastCalledWith(item, "always");

    await userEvent.click(denyBtn);
    expect(onResolve).toHaveBeenLastCalledWith(item, "deny");

    await userEvent.click(onceBtn);
    expect(onResolve).toHaveBeenLastCalledWith(item, "once");
  });

  it("高风险卡隐藏始终允许按钮，详情块切 bg-warning-soft 并完整展示越界路径", () => {
    const item = makeItem({
      toolUseId: "tu-high",
      toolName: "file_read",
      arguments: { path: "/etc/hosts/very/long/outside/workspace/path/secret.conf" },
      reason: "目标路径越出工作区边界",
      riskLevel: "high",
    });
    render(<ApprovalCard item={item} autoFocus onResolve={vi.fn()} />);

    const card = screen.getByRole("group", { name: "请求读取文件" });
    expect(within(card).getByText("高风险")).toBeInTheDocument();
    expect(within(card).queryByRole("button", { name: "始终允许" })).toBeNull();

    const denyBtn = within(card).getByRole("button", { name: "拒绝" });
    expect(denyBtn).toHaveFocus();
    expect(within(card).getByRole("button", { name: "仅本次允许" })).toBeInTheDocument();

    const detail = card.querySelector("pre");
    expect(detail).toHaveClass("bg-warning-soft");
    expect(detail).toHaveTextContent("/etc/hosts/very/long/outside/workspace/path/secret.conf");
  });

  it("多张卡并存时仅 autoFocus=true 的最新卡获得焦点，收敛态移除全部操作按钮", () => {
    const first = makeItem({ toolUseId: "tu-old", arguments: { command: "git status" } });
    const second = makeItem({ toolUseId: "tu-new", arguments: { command: "git diff" } });
    const { rerender } = render(
      <div>
        <ApprovalCard item={first} autoFocus={false} onResolve={vi.fn()} />
        <ApprovalCard item={second} autoFocus onResolve={vi.fn()} />
      </div>,
    );

    const denyButtons = screen.getAllByRole("button", { name: "拒绝" });
    expect(denyButtons[0]).not.toHaveFocus();
    expect(denyButtons[1]).toHaveFocus();

    rerender(
      <div>
        <ApprovalCard
          item={{ ...first, status: "approved", submittedDecision: "always" }}
          autoFocus={false}
          onResolve={vi.fn()}
        />
        <ApprovalCard
          item={{ ...second, status: "aborted" }}
          autoFocus={false}
          onResolve={vi.fn()}
        />
      </div>,
    );

    expect(screen.queryByRole("button")).toBeNull();
    expect(screen.getByText("已设为始终允许")).toBeInTheDocument();
    expect(screen.getByText("已中止")).toBeInTheDocument();
  });

  it("拒绝态展示原因，内联错误展示 role=alert 且不锁定重试", () => {
    const { rerender } = render(
      <ApprovalCard
        item={makeItem({
          error: { code: "INVALID_INPUT", message: "高风险操作禁止设为始终允许", retryable: false },
        })}
        autoFocus={false}
        onResolve={vi.fn()}
      />,
    );
    expect(screen.getByRole("alert")).toHaveTextContent("高风险操作禁止设为始终允许");
    expect(screen.getByRole("button", { name: "拒绝" })).toBeEnabled();

    rerender(
      <ApprovalCard
        item={makeItem({ status: "denied", resolvedReason: "用户取消该命令" })}
        autoFocus={false}
        onResolve={vi.fn()}
      />,
    );
    expect(screen.getByRole("status")).toHaveTextContent("已拒绝：用户取消该命令");
  });
});
