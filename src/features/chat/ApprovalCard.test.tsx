import { render, screen, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { describe, expect, it, vi } from "vitest";

import type { ApprovalCardItem } from "@/types/ui-chat";

import { ApprovalCard } from "./approval/ApprovalCard";

function makeItem(overrides?: Partial<ApprovalCardItem>): ApprovalCardItem {
  return {
    sessionId: "sess-1",
    runId: "run-1",
    stepIndex: 0,
    toolUseId: "tu-1",
    toolName: "exec",
    arguments: { command: "git status --short" },
    reason: "终端命令需人工确认",
    rememberOptions: [],
    status: "pending",
    ...overrides,
  };
}

describe("ApprovalCard 流内审批卡行为、焦点与记忆选项约束", () => {
  it("常规待审卡默认聚焦拒绝，展示记住规则与双作用域允许并回传结构化决策；无工作区禁用持久允许", async () => {
    const user = userEvent.setup({ delay: null });
    const onResolve = vi.fn();
    const item = makeItem({
      arguments: { command: "cargo test --workspace", cwd: "/repo/zach-agent" },
      rememberOptions: [
        { optionId: "cmd_prefix:cargo_test", label: "总是允许 `cargo test` 命令", payload: { kind: "command_prefix", shell: "gitBash", prefix: ["cargo", "test"] } },
      ],
    });
    const { rerender } = render(<ApprovalCard item={item} workspaceRoot={"C:\\work\\zach-agent"} autoFocus onResolve={onResolve} />);

    const card = screen.getByRole("group", { name: "请求执行终端命令" });
    expect(within(card).queryByText("高风险")).toBeNull();
    expect(card).toHaveTextContent("cwd: /repo/zach-agent");
    expect(card).toHaveTextContent("cargo test --workspace");
    const rememberBox = within(card).getByText("记住授权：").parentElement as HTMLElement;
    expect(rememberBox).toHaveTextContent("总是允许 cargo test 命令");
    expect(rememberBox.querySelector("code")).toHaveTextContent("cargo test");
    expect(within(card).getByRole("button", { name: "拒绝" })).toHaveFocus();

    await user.click(within(card).getByRole("button", { name: "本会话允许" }));
    expect(onResolve).toHaveBeenLastCalledWith(item, { kind: "approve_and_remember", optionId: "cmd_prefix:cargo_test", scope: "session" });
    await user.click(within(card).getByRole("button", { name: "本工作区持久允许" }));
    expect(onResolve).toHaveBeenLastCalledWith(item, { kind: "approve_and_remember", optionId: "cmd_prefix:cargo_test", scope: "workspace" });
    await user.click(within(card).getByRole("button", { name: "仅本次允许" }));
    expect(onResolve).toHaveBeenLastCalledWith(item, { kind: "approve_once" });

    // 多条规则：roving tabIndex + Home/End/方向键，workspaceRoot===null 禁用持久允许
    const multi = makeItem({
      toolName: "read",
      arguments: { path: "/etc/custom/a.conf" },
      rememberOptions: [
        { optionId: "ext_dir:read:0", label: "允许读取目录 `/etc/custom`", payload: { kind: "external_directory", canonicalDir: "/etc/custom", access: "read" } },
        { optionId: "ext_dir:read:1", label: "允许读取目录 `/opt/shared`", payload: { kind: "external_directory", canonicalDir: "/opt/shared", access: "read" } },
      ],
    });
    rerender(<ApprovalCard item={multi} workspaceRoot={null} autoFocus={false} onResolve={onResolve} />);
    const sessionBtn = screen.getByRole("button", { name: "本会话允许" });
    expect(sessionBtn).toBeEnabled();
    expect(screen.getByRole("button", { name: "本工作区持久允许" })).toBeDisabled();
    const r0 = screen.getByRole("radio", { name: /\/etc\/custom/ });
    const r1 = screen.getByRole("radio", { name: /\/opt\/shared/ });
    expect(r0).toHaveAttribute("tabindex", "0");
    expect(r1).toHaveAttribute("tabindex", "-1");
    expect(sessionBtn).toHaveAccessibleDescription("当前记住授权规则：允许读取目录 /etc/custom");
    r0.focus();
    await user.keyboard("{ArrowRight}");
    expect(r1).toHaveFocus();
    expect(sessionBtn).toHaveAccessibleDescription("当前记住授权规则：允许读取目录 /opt/shared");
    await user.keyboard("{Home}");
    expect(r0).toHaveFocus();
    await user.keyboard("{End}");
    expect(r1).toHaveFocus();

    rerender(<ApprovalCard item={multi} workspaceRoot="/repo/zach-agent" autoFocus={false} onResolve={onResolve} />);
    await user.click(screen.getByRole("button", { name: "本工作区持久允许" }));
    expect(onResolve).toHaveBeenLastCalledWith(multi, { kind: "approve_and_remember", optionId: "ext_dir:read:1", scope: "workspace" });
  });

  it("支持按需附带拒绝纠正反馈：IME 守卫、Enter 提交 Deny{feedback} 与 Esc 收起回焦不冒泡", async () => {
    const user = userEvent.setup({ delay: null });
    const onResolve = vi.fn();
    const parentEsc = vi.fn();
    const item = makeItem();
    render(
      <div onKeyDown={parentEsc}>
        <ApprovalCard item={item} autoFocus onResolve={onResolve} />
      </div>,
    );

    const denyBtn = screen.getByRole("button", { name: "拒绝" });
    await user.click(screen.getByRole("button", { name: "附带纠正反馈" }));
    const input = screen.getByLabelText("拒绝原因或纠正建议");
    expect(input).toHaveFocus();
    await user.type(input, "临时草稿");
    parentEsc.mockClear();
    await user.keyboard("{Escape}");
    expect(parentEsc).not.toHaveBeenCalled();
    expect(denyBtn).toHaveFocus();

    await user.click(screen.getByRole("button", { name: "附带纠正反馈" }));
    const input2 = screen.getByLabelText("拒绝原因或纠正建议");
    await user.type(input2, "  请改用 bun test  ");
    const composing = new KeyboardEvent("keydown", { key: "Enter", bubbles: true, cancelable: true });
    Object.defineProperty(composing, "isComposing", { value: true });
    input2.dispatchEvent(composing);
    expect(onResolve).not.toHaveBeenCalled();

    await user.keyboard("{Enter}");
    expect(onResolve).toHaveBeenLastCalledWith(item, { kind: "deny", feedback: "请改用 bun test" });
    await user.clear(input2);
    await user.click(denyBtn);
    expect(onResolve).toHaveBeenLastCalledWith(item, { kind: "deny" });
  });

  it("内置参数摘要：find 目录还原、write/edit diff 与 >400 行回退、read 行范围及 inline code", () => {
    const oldBig = Array.from({ length: 405 }, (_, i) => `old-line-${i + 1}`).join("\n");
    const newBig = Array.from({ length: 405 }, (_, i) => `new-line-${i + 1}`).join("\n");
    const { rerender } = render(
      <ApprovalCard item={makeItem({ toolName: "find", arguments: { path: "." }, reason: "" })} workspaceRoot={"C:\\work\\zach-agent"} autoFocus={false} onResolve={vi.fn()} />,
    );
    const findCard = screen.getByRole("group", { name: "请求查找工作区文件" });
    expect(findCard.querySelector("p")).toBeNull();
    expect(findCard.querySelector("pre")).toHaveTextContent("C:\\work\\zach-agent");

    rerender(
      <ApprovalCard item={makeItem({ toolName: "find", arguments: {}, reason: "子命令 `find` 命中规则" })} autoFocus={false} onResolve={vi.fn()} />,
    );
    expect(findCard.querySelector("pre")).toHaveTextContent("工作区根目录 (.)");
    expect(findCard.querySelector("p code")).toHaveTextContent("find");
    expect(findCard.querySelector("p")?.textContent).not.toContain("`");

    rerender(
      <ApprovalCard item={makeItem({ toolName: "edit", arguments: { path: "src/app.ts", edits: [{ old: "const a = 1;", new: "const a = 2;", all: true }] }, reason: "" })} autoFocus={false} onResolve={vi.fn()} />,
    );
    const editCard = screen.getByRole("group", { name: "请求编辑文件" });
    expect(editCard).toHaveTextContent("全部替换");
    expect(editCard).toHaveTextContent("- const a = 1;");
    expect(editCard).toHaveTextContent("+ const a = 2;");

    rerender(
      <ApprovalCard item={makeItem({ toolName: "edit", arguments: { path: "src/huge.ts", edits: [{ old: oldBig, new: newBig }] }, reason: "" })} autoFocus={false} onResolve={vi.fn()} />,
    );
    expect(within(editCard).getByText("原文")).toBeInTheDocument();
    expect(editCard).toHaveTextContent("new-line-405");

    rerender(
      <ApprovalCard item={makeItem({ toolName: "read", arguments: { path: "README.md", offset: 10, limit: 20 }, reason: "参数 `path` 越界" })} autoFocus onResolve={vi.fn()} />,
    );
    const readCard = screen.getByRole("group", { name: "请求读取文件" });
    expect(readCard.querySelector("pre")).toHaveTextContent("README.md · 第 10–29 行");
    expect(within(readCard).queryByRole("button", { name: "本会话允许" })).toBeNull();
    expect(within(readCard).getByRole("button", { name: "拒绝" })).toHaveFocus();
  });

  it("多卡焦点隔离、approved 退场及 denied/aborted 轻量状态行与内联错误展示", () => {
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
        <ApprovalCard item={{ ...first, status: "approved", submittedDecision: { kind: "approve_once" } }} autoFocus={false} onResolve={vi.fn()} />
        <ApprovalCard item={{ ...second, status: "aborted" }} autoFocus={false} onResolve={vi.fn()} />
      </div>,
    );
    expect(screen.queryByRole("group")).toBeNull();
    expect(screen.queryByRole("button")).toBeNull();
    const abortedRow = screen.getByRole("status");
    expect(abortedRow.querySelector("pre")).toBeNull();
    expect(abortedRow).toHaveTextContent("请求执行终端命令");
    expect(abortedRow).toHaveTextContent("已中止");

    rerender(<ApprovalCard item={makeItem({ error: { code: "INVALID_INPUT", message: "高风险禁止持久允许", retryable: false } })} autoFocus={false} onResolve={vi.fn()} />);
    expect(screen.getByRole("alert")).toHaveTextContent("高风险禁止持久允许");
    expect(screen.getByRole("button", { name: "拒绝" })).toBeEnabled();

    rerender(<ApprovalCard item={makeItem({ status: "denied", resolvedReason: "用户取消该命令" })} autoFocus={false} onResolve={vi.fn()} />);
    const deniedRow = screen.getByRole("status");
    expect(deniedRow.querySelector("pre")).toBeNull();
    expect(deniedRow).toHaveTextContent("已拒绝：用户取消该命令");

    rerender(<ApprovalCard item={makeItem({ status: "denied" })} autoFocus={false} onResolve={vi.fn()} />);
    expect(screen.getByRole("status").textContent).not.toContain("已拒绝：");
  });
});
