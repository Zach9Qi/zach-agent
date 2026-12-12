import { render, screen, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { describe, expect, it, vi } from "vitest";

import type { RewindPreviewDto } from "@/types/ipc-chat";

import { RewindConfirmDialog } from "./RewindConfirmDialog";

function makePreview(overrides?: Partial<RewindPreviewDto>): RewindPreviewDto {
  return {
    sessionId: "sess-1",
    messageId: "sess-1:msg:0",
    targetContent: "请重构模块",
    removedUserTurns: 1,
    subsequentUserTurns: 0,
    affectedFiles: [],
    hasTerminalExec: false,
    ...overrides,
  };
}

describe("RewindConfirmDialog", () => {
  it("打开时默认焦点落在取消按钮，无文件变更时展示明确提示", () => {
    render(
      <RewindConfirmDialog
        preview={makePreview()}
        currentWorkspaceRoot="/repo/main"
        submitting={false}
        submitError={null}
        onConfirm={vi.fn()}
        onClose={vi.fn()}
      />,
    );

    const dialog = screen.getByRole("dialog", { name: "回退到此消息" });
    expect(within(dialog).getByRole("button", { name: "取消" })).toHaveFocus();
    expect(within(dialog).getByText("将清除本条消息与本轮回复，并将本条内容回填到输入框。")).toBeVisible();
    expect(within(dialog).getByText("本次回退不涉及文件变更（仅回退对话）")).toBeVisible();
    expect(within(dialog).getByRole("button", { name: "确认回退" })).toBeEnabled();
    expect(within(dialog).queryByText(/终端命令/)).toBeNull();
  });

  it("完整展示后续清除轮数、各类受影响文件、工作区外与跨工作区标注及终端警示", async () => {
    const user = userEvent.setup({ delay: null });
    const onConfirm = vi.fn();

    render(
      <RewindConfirmDialog
        preview={makePreview({
          removedUserTurns: 3,
          subsequentUserTurns: 2,
          hasTerminalExec: true,
          affectedFiles: [
            {
              displayPath: "src/app.ts",
              canonicalPath: "C:\\Repo\\Main\\src\\app.ts",
              workspaceRoot: "C:\\Repo\\Main",
              insideWorkspace: true,
              action: "restore",
            },
            {
              displayPath: "src/new-file.ts",
              canonicalPath: "C:\\Repo\\Other\\src\\new-file.ts",
              workspaceRoot: "C:\\Repo\\Other",
              insideWorkspace: true,
              action: "delete",
            },
            {
              displayPath: "C:\\Temp\\huge.bin",
              canonicalPath: "C:\\Temp\\huge.bin",
              workspaceRoot: "C:\\Repo\\Main",
              insideWorkspace: false,
              action: "unrestorable",
              unrestorableByteLen: 3 * 1024 * 1024,
            },
          ],
        })}
        currentWorkspaceRoot="c:/repo/main/"
        submitting={false}
        submitError={null}
        onConfirm={onConfirm}
        onClose={vi.fn()}
      />,
    );

    const dialog = screen.getByRole("dialog", { name: "回退到此消息" });
    expect(within(dialog).getByText(/后续 2 轮对话/)).toBeVisible();

    const list = within(dialog).getByRole("list", { name: "受影响文件清单" });
    const items = within(list).getAllByRole("listitem");
    expect(items).toHaveLength(3);

    // 同工作区（忽略 Windows 盘符大小写与斜杠差异）不冗余标注工作区外/其他工作区。
    expect(items[0]).toHaveTextContent("src/app.ts");
    expect(items[0]).toHaveTextContent("恢复原内容");
    expect(items[0]).not.toHaveTextContent("其他工作区");
    expect(items[0]).not.toHaveTextContent("工作区外");

    // 跨工作区条目明确标注来源工作区名。
    expect(items[1]).toHaveTextContent("src/new-file.ts");
    expect(items[1]).toHaveTextContent("删除新建文件");
    expect(items[1]).toHaveTextContent("其他工作区 · Other");

    // 工作区外与超限不可自动还原条目明确展示容量与警示。
    expect(items[2]).toHaveTextContent("C:\\Temp\\huge.bin");
    expect(items[2]).toHaveTextContent("工作区外");
    expect(items[2]).toHaveTextContent("超限（3.0 MiB），无法自动还原");

    expect(
      within(dialog).getByText("相关轮次执行过终端命令，终端产生的文件或环境改动不会被自动回退。"),
    ).toBeVisible();

    await user.click(within(dialog).getByRole("button", { name: "确认回退" }));
    expect(onConfirm).toHaveBeenCalledTimes(1);
  });

  it("存在 blockedReason 时内联提示阻断原因并禁用确认按钮", async () => {
    const user = userEvent.setup({ delay: null });
    const onConfirm = vi.fn();

    render(
      <RewindConfirmDialog
        preview={makePreview({
          blockedReason: "工作区目录 `/repo/missing` 已不存在",
        })}
        currentWorkspaceRoot="/repo/missing"
        submitting={false}
        submitError={null}
        onConfirm={onConfirm}
        onClose={vi.fn()}
      />,
    );

    const dialog = screen.getByRole("dialog", { name: "回退到此消息" });
    expect(within(dialog).getByRole("alert")).toHaveTextContent(
      "无法执行回退：工作区目录 `/repo/missing` 已不存在",
    );
    const confirmBtn = within(dialog).getByRole("button", { name: "确认回退" });
    expect(confirmBtn).toBeDisabled();

    await user.click(confirmBtn);
    expect(onConfirm).not.toHaveBeenCalled();
  });

  it("提交中禁用取消与确认并阻止 Escape 关闭，失败时在底栏展示错误", async () => {
    const user = userEvent.setup({ delay: null });
    const onClose = vi.fn();

    const { rerender } = render(
      <RewindConfirmDialog
        preview={makePreview()}
        currentWorkspaceRoot={null}
        submitting={true}
        submitError={null}
        onConfirm={vi.fn()}
        onClose={onClose}
      />,
    );

    const dialog = screen.getByRole("dialog", { name: "回退到此消息" });
    expect(within(dialog).getByRole("button", { name: "取消" })).toBeDisabled();
    expect(within(dialog).getByRole("button", { name: "回退中…" })).toBeDisabled();
    await user.keyboard("{Escape}");
    expect(onClose).not.toHaveBeenCalled();

    rerender(
      <RewindConfirmDialog
        preview={makePreview()}
        currentWorkspaceRoot={null}
        submitting={false}
        submitError={{
          code: "STORAGE_ERROR",
          message: "磁盘权限拒绝，未能恢复文件",
          retryable: false,
        }}
        onConfirm={vi.fn()}
        onClose={onClose}
      />,
    );

    expect(within(dialog).getByRole("alert")).toHaveTextContent("磁盘权限拒绝，未能恢复文件");
    await user.click(within(dialog).getByRole("button", { name: "取消" }));
    expect(onClose).toHaveBeenCalledTimes(1);
  });
});
