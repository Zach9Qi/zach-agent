import { render, screen } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { describe, expect, it, vi } from "vitest";

import { WorkspaceContentTrustDialog } from "./WorkspaceContentTrustDialog";

function deferred<T>() {
  let resolve!: (value: T) => void;
  let reject!: (reason?: unknown) => void;
  const promise = new Promise<T>((res, rej) => {
    resolve = res;
    reject = rej;
  });
  return { promise, resolve, reject };
}

describe("WorkspaceContentTrustDialog 首次外部目录内容信任弹窗", () => {
  it("默认聚焦安全侧「暂不信任」，展示工作区路径与权责边界说明，且确认后落盘对应决定", async () => {
    const user = userEvent.setup({ delay: null });
    const onConfirm = vi.fn().mockResolvedValue(undefined);
    const onClose = vi.fn();

    render(
      <WorkspaceContentTrustDialog
        workspaceRoot={"C:\\Users\\demo\\project-x"}
        onConfirm={onConfirm}
        onClose={onClose}
      />,
    );

    const dialog = screen.getByRole("dialog", { name: "是否信任此工作区内容？" });
    expect(dialog).toBeVisible();
    expect(dialog).toHaveTextContent("C:\\Users\\demo\\project-x");
    expect(dialog).toHaveTextContent(
      "信任后将自动加载该目录内的规则文件与局部技能；文件写入与终端命令仍按会话权限模式审批。",
    );

    const untrustedBtn = screen.getByRole("button", { name: "暂不信任" });
    const trustedBtn = screen.getByRole("button", { name: "信任此工作区" });
    expect(untrustedBtn).toHaveFocus();

    await user.click(untrustedBtn);
    expect(onConfirm).toHaveBeenNthCalledWith(1, "untrusted");

    await user.click(trustedBtn);
    expect(onConfirm).toHaveBeenNthCalledWith(2, "trusted");
    expect(onClose).not.toHaveBeenCalled();
  });

  it("Escape 与关闭按钮仅关闭弹窗而不写入决定；提交期间锁定弹窗并在失败时内联报错留窗", async () => {
    const user = userEvent.setup({ delay: null });
    const pending = deferred<undefined>();
    const onConfirm = vi.fn().mockReturnValueOnce(pending.promise);
    const onClose = vi.fn();

    render(
      <WorkspaceContentTrustDialog
        workspaceRoot="/repo/external"
        onConfirm={onConfirm}
        onClose={onClose}
      />,
    );

    await user.keyboard("{Escape}");
    expect(onClose).toHaveBeenCalledTimes(1);
    expect(onConfirm).not.toHaveBeenCalled();

    await user.click(screen.getByRole("button", { name: "信任此工作区" }));
    expect(screen.getByRole("button", { name: "正在保存…" })).toBeDisabled();
    expect(screen.getByRole("button", { name: "暂不信任" })).toBeDisabled();
    expect(screen.getByRole("button", { name: "关闭对话框" })).toBeDisabled();

    // 提交进行中按 Escape 不得关闭。
    await user.keyboard("{Escape}");
    expect(onClose).toHaveBeenCalledTimes(1);

    pending.reject({ code: "STORAGE_ERROR", message: "策略写盘失败", retryable: true });
    expect(await screen.findByRole("alert")).toHaveTextContent("策略写盘失败");
    expect(screen.getByRole("button", { name: "信任此工作区" })).toBeEnabled();
    expect(onClose).toHaveBeenCalledTimes(1);
  });
});
