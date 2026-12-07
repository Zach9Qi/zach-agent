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
  it("常规风险卡默认焦点落在拒绝按钮，展示中性图标、无普通风险标签与本会话始终允许按钮", async () => {
    const onResolve = vi.fn();
    const item = makeItem({
      arguments: {
        command: "cargo test --workspace --all-targets -- --nocapture",
        cwd: "/repo/zach-agent",
      },
    });
    render(<ApprovalCard item={item} autoFocus onResolve={onResolve} />);

    const card = screen.getByRole("group", { name: "请求执行终端命令" });
    expect(within(card).queryByText("普通风险")).toBeNull();
    expect(card.querySelector(".text-warning")).toBeNull();
    expect(within(card).getByText("终端命令需人工确认")).toBeInTheDocument();

    const detail = card.querySelector("pre");
    expect(detail).toHaveClass("bg-surface-subtle");
    expect(detail).not.toHaveClass("bg-warning-soft");
    expect(detail).toHaveTextContent("cwd: /repo/zach-agent");
    expect(detail).toHaveTextContent("cargo test --workspace --all-targets -- --nocapture");

    const buttons = within(card).getAllByRole("button");
    expect(buttons.map((button) => button.textContent)).toEqual(["本会话始终允许", "拒绝", "仅本次允许"]);
    const alwaysBtn = within(card).getByRole("button", { name: "本会话始终允许" });
    const denyBtn = within(card).getByRole("button", { name: "拒绝" });
    const onceBtn = within(card).getByRole("button", { name: "仅本次允许" });
    expect(denyBtn).toHaveFocus();
    expect(onceBtn).toHaveClass("bg-ink");

    await userEvent.click(alwaysBtn);
    expect(onResolve).toHaveBeenLastCalledWith(item, "always");

    await userEvent.click(denyBtn);
    expect(onResolve).toHaveBeenLastCalledWith(item, "deny");

    await userEvent.click(onceBtn);
    expect(onResolve).toHaveBeenLastCalledWith(item, "once");
  });

  it("常规 file_list 过滤后端默认回退黑话、统一动词为“列出”并还原工作区真实目录", () => {
    const defaultReason = "工具 `file_list` 未命中任何放行规则，按默认策略需人工审批";
    const { rerender } = render(
      <ApprovalCard
        item={makeItem({
          toolName: "file_list",
          arguments: { path: "." },
          reason: defaultReason,
          riskLevel: "medium",
        })}
        workspaceRoot={"C:\\work\\zach-agent"}
        autoFocus={false}
        onResolve={vi.fn()}
      />,
    );

    const card = screen.getByRole("group", { name: "请求列出目录" });
    expect(within(card).queryByText(/未命中任何放行规则/)).toBeNull();
    expect(card.querySelector("pre")).toHaveTextContent("C:\\work\\zach-agent");
    expect(card.querySelector(".text-warning")).toBeNull();

    // 无 workspaceRoot 时对 "." 回退为可读描述而非孤立的点。
    rerender(
      <ApprovalCard
        item={makeItem({
          toolName: "file_list",
          arguments: { path: "." },
          reason: "子命令 `file_list` 命中自定义规则，需人工确认",
          riskLevel: "medium",
        })}
        autoFocus={false}
        onResolve={vi.fn()}
      />,
    );
    expect(card.querySelector("pre")).toHaveTextContent("工作区根目录 (.)");
    // 非默认原因保留，并将反引号片段渲染为行内 code 元素而非裸露反引号。
    const inlineCode = card.querySelector("p code");
    expect(inlineCode).not.toBeNull();
    expect(inlineCode).toHaveTextContent("file_list");
    expect(card.querySelector("p")?.textContent).not.toContain("`");
  });

  it("file_write 与 file_edit 在路径下方完整展示写入内容与 diff 预览，file_read 附带行范围", () => {
    const { rerender } = render(
      <ApprovalCard
        item={makeItem({
          toolName: "file_write",
          arguments: { path: "src/app.ts", content: "const a = 1;\nconst b = 2;" },
          reason: "",
        })}
        autoFocus={false}
        onResolve={vi.fn()}
      />,
    );
    const writeCard = screen.getByRole("group", { name: "请求写入文件" });
    expect(writeCard).toHaveTextContent("src/app.ts");
    expect(writeCard.querySelector("pre")).toHaveTextContent("const a = 1;");
    expect(writeCard.querySelector("pre")).toHaveTextContent("const b = 2;");

    rerender(
      <ApprovalCard
        item={makeItem({
          toolName: "file_edit",
          arguments: {
            path: "src/app.ts",
            old_string: "const a = 1;",
            new_string: "const a = 2;",
            replace_all: true,
          },
          reason: "",
        })}
        autoFocus={false}
        onResolve={vi.fn()}
      />,
    );
    const editCard = screen.getByRole("group", { name: "请求编辑文件" });
    expect(editCard).toHaveTextContent("src/app.ts");
    expect(editCard).toHaveTextContent("全部替换");
    expect(editCard.querySelector('[data-diff-line="del"]')).toHaveTextContent("- const a = 1;");
    expect(editCard.querySelector('[data-diff-line="add"]')).toHaveTextContent("+ const a = 2;");

    rerender(
      <ApprovalCard
        item={makeItem({
          toolName: "file_read",
          arguments: { path: "README.md", offset: 10, limit: 20 },
          reason: "",
        })}
        autoFocus={false}
        onResolve={vi.fn()}
      />,
    );
    const readCard = screen.getByRole("group", { name: "请求读取文件" });
    expect(readCard.querySelector("pre")).toHaveTextContent("README.md · 第 10–29 行");
  });

  it("高风险卡显示琥珀告警并隐藏本会话始终允许，详情块切 bg-warning-soft 并完整展示越界路径与原因", () => {
    const item = makeItem({
      toolUseId: "tu-high",
      toolName: "file_read",
      arguments: { path: "/etc/hosts/very/long/outside/workspace/path/secret.conf" },
      reason: "参数 `path` 位于工作区之外",
      riskLevel: "high",
    });
    render(<ApprovalCard item={item} autoFocus onResolve={vi.fn()} />);

    const card = screen.getByRole("group", { name: "请求读取文件" });
    expect(within(card).getByText("高风险")).toHaveClass("text-warning");
    expect(card.querySelector("svg.text-warning")).not.toBeNull();
    expect(within(card).queryByRole("button", { name: "本会话始终允许" })).toBeNull();
    expect(card.querySelector("p code")).toHaveTextContent("path");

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
    expect(screen.getByText("已在本会话始终允许")).toBeInTheDocument();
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
