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
  it("常规待审卡默认焦点落在拒绝按钮，展示中性图标、具象记住规则与双作用域允许按钮并回传结构化决策", async () => {
    const onResolve = vi.fn();
    const item = makeItem({
      arguments: {
        command: "cargo test --workspace --all-targets -- --nocapture",
        cwd: "/repo/zach-agent",
      },
      rememberOptions: [
        {
          optionId: "cmd_prefix:cargo_test",
          label: "总是允许 `cargo test` 命令",
          payload: { kind: "command_prefix", shell: "gitBash", prefix: ["cargo", "test"] },
        },
      ],
    });
    render(
      <ApprovalCard
        item={item}
        workspaceRoot={"C:\\work\\zach-agent"}
        autoFocus
        onResolve={onResolve}
      />,
    );

    const card = screen.getByRole("group", { name: "请求执行终端命令" });
    expect(card).toHaveAttribute("data-approval-status", "pending");
    expect(within(card).queryByText("普通风险")).toBeNull();
    expect(within(card).queryByText("高风险")).toBeNull();
    expect(within(card).getByText("终端命令需人工确认")).toBeInTheDocument();

    const detail = card.querySelector("[data-approval-detail]");
    expect(detail).not.toBeNull();
    expect(detail).toHaveTextContent("cwd: /repo/zach-agent");
    expect(detail).toHaveTextContent("cargo test --workspace --all-targets -- --nocapture");

    const rememberDesc = card.querySelector("[data-approval-remember-label]");
    expect(rememberDesc).not.toBeNull();
    expect(rememberDesc).toHaveTextContent("记住授权：总是允许 cargo test 命令");
    expect(rememberDesc?.querySelector("code")).toHaveTextContent("cargo test");

    const buttons = within(card).getAllByRole("button");
    expect(buttons.map((button) => button.textContent)).toEqual([
      "附带纠正反馈",
      "本会话允许",
      "本工作区持久允许",
      "拒绝",
      "仅本次允许",
    ]);
    const sessionBtn = within(card).getByRole("button", { name: "本会话允许" });
    const workspaceBtn = within(card).getByRole("button", { name: "本工作区持久允许" });
    const denyBtn = within(card).getByRole("button", { name: "拒绝" });
    const onceBtn = within(card).getByRole("button", { name: "仅本次允许" });
    expect(denyBtn).toHaveFocus();
    expect(workspaceBtn).toBeEnabled();

    await userEvent.setup({ delay: null }).click(sessionBtn);
    expect(onResolve).toHaveBeenLastCalledWith(item, {
      kind: "approve_and_remember",
      optionId: "cmd_prefix:cargo_test",
      scope: "session",
    });

    await userEvent.setup({ delay: null }).click(workspaceBtn);
    expect(onResolve).toHaveBeenLastCalledWith(item, {
      kind: "approve_and_remember",
      optionId: "cmd_prefix:cargo_test",
      scope: "workspace",
    });

    await userEvent.setup({ delay: null }).click(denyBtn);
    expect(onResolve).toHaveBeenLastCalledWith(item, { kind: "deny" });

    await userEvent.setup({ delay: null }).click(onceBtn);
    expect(onResolve).toHaveBeenLastCalledWith(item, { kind: "approve_once" });
  });

  it("未绑定工作区（workspaceRoot === null）时禁用本工作区持久允许，多条记住规则支持切换选择", async () => {
    const onResolve = vi.fn();
    const item = makeItem({
      toolName: "read",
      arguments: { path: "/etc/custom/a.conf" },
      rememberOptions: [
        {
          optionId: "ext_dir:read:0",
          label: "允许读取目录 `/etc/custom`",
          payload: { kind: "external_directory", canonicalDir: "/etc/custom", access: "read" },
        },
        {
          optionId: "ext_dir:read:1",
          label: "允许读取目录 `/opt/shared`",
          payload: { kind: "external_directory", canonicalDir: "/opt/shared", access: "read" },
        },
      ],
    });
    const { rerender } = render(
      <ApprovalCard item={item} workspaceRoot={null} autoFocus={false} onResolve={onResolve} />,
    );

    const sessionBtn = screen.getByRole("button", { name: "本会话允许" });
    const workspaceBtn = screen.getByRole("button", { name: "本工作区持久允许" });
    expect(sessionBtn).toBeEnabled();
    expect(workspaceBtn).toBeDisabled();

    // 多条规则提供 roving tabIndex 与方向键/Home/End 导航，且 aria-describedby 仅描述当前已选规则。
    const firstRadio = screen.getByRole("radio", { name: /\/etc\/custom/ });
    const secondRadio = screen.getByRole("radio", { name: /\/opt\/shared/ });
    expect(firstRadio).toHaveAttribute("tabindex", "0");
    expect(secondRadio).toHaveAttribute("tabindex", "-1");
    expect(sessionBtn).toHaveAccessibleDescription("当前记住授权规则：允许读取目录 /etc/custom");

    firstRadio.focus();
    await userEvent.setup({ delay: null }).keyboard("{ArrowRight}");
    expect(secondRadio).toHaveFocus();
    expect(secondRadio).toHaveAttribute("aria-checked", "true");
    expect(secondRadio).toHaveAttribute("tabindex", "0");
    expect(firstRadio).toHaveAttribute("tabindex", "-1");
    expect(sessionBtn).toHaveAccessibleDescription("当前记住授权规则：允许读取目录 /opt/shared");

    await userEvent.setup({ delay: null }).keyboard("{Home}");
    expect(firstRadio).toHaveFocus();
    expect(firstRadio).toHaveAttribute("aria-checked", "true");
    await userEvent.setup({ delay: null }).keyboard("{End}");
    expect(secondRadio).toHaveFocus();
    expect(secondRadio).toHaveAttribute("aria-checked", "true");

    // 绑定工作区后恢复可用，并支持切换选择第 2 条规则。
    rerender(
      <ApprovalCard
        item={item}
        workspaceRoot="/repo/zach-agent"
        autoFocus={false}
        onResolve={onResolve}
      />,
    );
    expect(screen.getByRole("button", { name: "本工作区持久允许" })).toBeEnabled();
    await userEvent.setup({ delay: null }).click(screen.getByRole("button", { name: "本工作区持久允许" }));
    expect(onResolve).toHaveBeenLastCalledWith(item, {
      kind: "approve_and_remember",
      optionId: "ext_dir:read:1",
      scope: "workspace",
    });
  });

  it("支持按需附带拒绝纠正反馈：默认焦点仍在拒绝，支持直接拒绝、Enter 提交 Deny { feedback }、IME 守卫与 Esc 收起回焦", async () => {
    const onResolve = vi.fn();
    const parentEsc = vi.fn();
    const item = makeItem({ rememberOptions: [] });

    render(
      <div onKeyDown={parentEsc}>
        <ApprovalCard item={item} autoFocus onResolve={onResolve} />
      </div>,
    );

    const denyBtn = screen.getByRole("button", { name: "拒绝" });
    expect(denyBtn).toHaveFocus();

    // 点击「附带纠正反馈」展开单行输入并聚焦，按 Escape 清空收起并回焦「拒绝」且不冒泡全局 Escape。
    await userEvent.setup({ delay: null }).click(screen.getByRole("button", { name: "附带纠正反馈" }));
    const input = screen.getByLabelText("拒绝原因或纠正建议");
    expect(input).toHaveFocus();
    await userEvent.setup({ delay: null }).type(input, "临时草稿");
    parentEsc.mockClear();
    await userEvent.setup({ delay: null }).keyboard("{Escape}");
    expect(parentEsc).not.toHaveBeenCalled();
    expect(screen.queryByLabelText("拒绝原因或纠正建议")).toBeNull();
    expect(denyBtn).toHaveFocus();

    // 再次展开并输入纠正建议，IME 合成态 Enter 不提交，非合成态 Enter 与点击「拒绝」均提交 { kind: "deny", feedback }。
    await userEvent.setup({ delay: null }).click(screen.getByRole("button", { name: "附带纠正反馈" }));
    const inputAgain = screen.getByLabelText("拒绝原因或纠正建议");
    await userEvent.setup({ delay: null }).type(inputAgain, "  请改用 bun test  ");

    const composingEnter = new KeyboardEvent("keydown", {
      key: "Enter",
      bubbles: true,
      cancelable: true,
    });
    Object.defineProperty(composingEnter, "isComposing", { value: true });
    inputAgain.dispatchEvent(composingEnter);
    expect(onResolve).not.toHaveBeenCalled();

    await userEvent.setup({ delay: null }).keyboard("{Enter}");
    expect(onResolve).toHaveBeenLastCalledWith(item, {
      kind: "deny",
      feedback: "请改用 bun test",
    });

    await userEvent.setup({ delay: null }).clear(inputAgain);
    await userEvent.setup({ delay: null }).click(denyBtn);
    expect(onResolve).toHaveBeenLastCalledWith(item, { kind: "deny" });
  });

  it("常规 find 在空原因时不渲染说明行，并还原工作区真实目录", () => {
    const { rerender } = render(
      <ApprovalCard
        item={makeItem({
          toolName: "find",
          arguments: { path: "." },
          reason: "",
          rememberOptions: [],
        })}
        workspaceRoot={"C:\\work\\zach-agent"}
        autoFocus={false}
        onResolve={vi.fn()}
      />,
    );

    const card = screen.getByRole("group", { name: "请求查找工作区文件" });
    expect(card.querySelector("p")).toBeNull();
    expect(within(card).queryByText("高风险")).toBeNull();
    expect(card.querySelector("pre")).toHaveTextContent("C:\\work\\zach-agent");

    // 无 workspaceRoot 时对 "." 回退为可读描述而非孤立的点。
    rerender(
      <ApprovalCard
        item={makeItem({
          toolName: "find",
          arguments: {},
          reason: "子命令 `find` 命中自定义规则，需人工确认",
          rememberOptions: [],
        })}
        autoFocus={false}
        onResolve={vi.fn()}
      />,
    );
    expect(card.querySelector("pre")).toHaveTextContent("工作区根目录 (.)");
    // 非默认原因保留，并将反引号片段渲染为行内 code 元素而非裸露反引号。
    const inlineCode = card.querySelector("p code");
    expect(inlineCode).not.toBeNull();
    expect(inlineCode).toHaveTextContent("find");
    expect(card.querySelector("p")?.textContent).not.toContain("`");
  });

  it("write 与 edit 在路径下方完整展示写入内容与多段 diff 预览，read 附带行范围", () => {
    const { rerender } = render(
      <ApprovalCard
        item={makeItem({
          toolName: "write",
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
          toolName: "edit",
          arguments: {
            path: "src/app.ts",
            edits: [{ old: "const a = 1;", new: "const a = 2;", all: true }],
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
          toolName: "read",
          arguments: { path: "README.md", offset: 10, limit: 20 },
          reason: "",
        })}
        autoFocus={false}
        onResolve={vi.fn()}
      />,
    );
    const readCard = screen.getByRole("group", { name: "请求读取文件" });
    expect(readCard.querySelector("pre")).toHaveTextContent("README.md · 第 10–29 行");

    rerender(
      <ApprovalCard
        item={makeItem({
          toolName: "custom_plugin_tool",
          arguments: { target: "demo" },
          reason: "",
        })}
        autoFocus={false}
        onResolve={vi.fn()}
      />,
    );
    const genericCard = screen.getByRole("group", { name: "请求执行工具 custom_plugin_tool" });
    expect(genericCard.querySelector("pre")).toHaveTextContent('"target": "demo"');
  });

  it("edit 超过 400 行无法 diff 时完整回退原文/新文，残缺入参回退路径，并直接展示非空原因与 inline code", () => {
    const oldBig = Array.from({ length: 405 }, (_, i) => `old-line-${i + 1}`).join("\n");
    const newBig = Array.from({ length: 405 }, (_, i) => `new-line-${i + 1}`).join("\n");
    const { rerender } = render(
      <ApprovalCard
        item={makeItem({
          toolName: "edit",
          arguments: { path: "src/huge.ts", edits: [{ old: oldBig, new: newBig }] },
          reason: "",
          rememberOptions: [],
        })}
        autoFocus={false}
        onResolve={vi.fn()}
      />,
    );
    const bigCard = screen.getByRole("group", { name: "请求编辑文件" });
    expect(bigCard.querySelector("[data-approval-detail]")).not.toBeNull();
    expect(within(bigCard).queryByText("高风险")).toBeNull();
    expect(within(bigCard).getByText("原文")).toBeInTheDocument();
    expect(within(bigCard).getByText("新文")).toBeInTheDocument();
    expect(bigCard).toHaveTextContent("old-line-405");
    expect(bigCard).toHaveTextContent("new-line-405");

    rerender(
      <ApprovalCard
        item={makeItem({
          toolName: "edit",
          arguments: { path: "src/simple.ts" },
          reason: "",
          rememberOptions: [],
        })}
        autoFocus={false}
        onResolve={vi.fn()}
      />,
    );
    expect(bigCard.querySelector("pre")).toHaveTextContent("src/simple.ts");

    rerender(
      <ApprovalCard
        item={makeItem({
          toolName: "write",
          arguments: { path: "/etc/outside.conf", content: "key=value" },
          reason: "工具 `write` 目标位于受保护路径或工作区外，需人工审批",
          rememberOptions: [],
        })}
        autoFocus={false}
        onResolve={vi.fn()}
      />,
    );
    const writeCard = screen.getByRole("group", { name: "请求写入文件" });
    const writeDetail = writeCard.querySelector("[data-approval-detail]");
    expect(writeDetail).not.toBeNull();
    expect(writeDetail).toHaveTextContent("/etc/outside.conf");
    expect(writeDetail).toHaveTextContent("key=value");
    expect(within(writeCard).queryByText("高风险")).toBeNull();
    expect(writeCard.querySelector("p")).toHaveTextContent("需人工审批");
    expect(writeCard.querySelector("p code")).toHaveTextContent("write");
  });

  it("无 rememberOptions 时隐藏本会话允许按钮，完整展示越界路径与原因且默认聚焦拒绝", () => {
    const item = makeItem({
      toolUseId: "tu-outside",
      toolName: "read",
      arguments: { path: "/etc/hosts/very/long/outside/workspace/path/secret.conf" },
      reason: "参数 `path` 位于工作区之外",
      rememberOptions: [],
    });
    render(<ApprovalCard item={item} autoFocus onResolve={vi.fn()} />);

    const card = screen.getByRole("group", { name: "请求读取文件" });
    expect(within(card).queryByText("高风险")).toBeNull();
    expect(within(card).queryByRole("button", { name: "本会话允许" })).toBeNull();
    expect(within(card).queryByRole("button", { name: "本工作区持久允许" })).toBeNull();
    expect(card.querySelector("p code")).toHaveTextContent("path");

    const denyBtn = within(card).getByRole("button", { name: "拒绝" });
    expect(denyBtn).toHaveFocus();
    expect(within(card).getByRole("button", { name: "仅本次允许" })).toBeInTheDocument();

    const detail = card.querySelector("[data-approval-detail]");
    expect(detail).not.toBeNull();
    expect(detail).toHaveTextContent("/etc/hosts/very/long/outside/workspace/path/secret.conf");
  });

  it("多张卡并存时仅 autoFocus=true 的最新卡获得焦点；批准态直接退场，中止态收敛为单行轻量状态且无大卡片框", () => {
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
          item={{
            ...first,
            status: "approved",
            submittedDecision: { kind: "approve_and_remember", optionId: "cmd_prefix:git_status", scope: "session" },
          }}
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
    // 批准通过后直接退场，不留 DOM 占位。
    expect(document.querySelector('[data-approval-card="tu-old"]')).toBeNull();
    expect(screen.queryByText("已在本会话始终允许")).toBeNull();
    // 无工具行兜底的中止态收敛为无详情块、无操作按钮的轻量状态行。
    const abortedRow = document.querySelector('[data-approval-card="tu-new"]') as HTMLElement;
    expect(abortedRow).not.toBeNull();
    expect(abortedRow).toHaveAttribute("role", "status");
    expect(abortedRow).toHaveAttribute("data-approval-status", "aborted");
    expect(abortedRow.querySelector("pre")).toBeNull();
    expect(abortedRow.querySelector("[data-approval-detail]")).toBeNull();
    expect(abortedRow).toHaveTextContent("请求执行终端命令");
    expect(abortedRow).toHaveTextContent("已中止");
  });

  it("无工具行兜底的拒绝态收敛为单行危险状态，内联错误展示 role=alert 且不锁定重试", () => {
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
    const deniedRow = screen.getByRole("status");
    expect(deniedRow).toHaveAttribute("data-approval-status", "denied");
    expect(deniedRow.querySelector("pre")).toBeNull();
    expect(deniedRow.querySelector("[data-approval-detail]")).toBeNull();
    expect(within(deniedRow).queryAllByRole("button")).toHaveLength(0);
    expect(deniedRow).toHaveTextContent("请求执行终端命令");
    expect(deniedRow).toHaveTextContent("已拒绝：用户取消该命令");

    // 无 resolvedReason 时回退为纯净“已拒绝”，不出现多余冒号。
    rerender(
      <ApprovalCard
        item={makeItem({ status: "denied" })}
        autoFocus={false}
        onResolve={vi.fn()}
      />,
    );
    const deniedNoReasonRow = screen.getByRole("status");
    expect(deniedNoReasonRow).toHaveTextContent("请求执行终端命令 · 已拒绝");
    expect(deniedNoReasonRow.textContent).not.toContain("已拒绝：");

    rerender(
      <ApprovalCard
        item={makeItem({ status: "approved", submittedDecision: { kind: "approve_once" } })}
        autoFocus={false}
        onResolve={vi.fn()}
      />,
    );
    expect(document.querySelector("[data-approval-card]")).toBeNull();
  });
});
