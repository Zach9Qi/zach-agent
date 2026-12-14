import { act, render, screen, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { describe, expect, it, vi } from "vitest";

import type { SecurityPolicyDto } from "@/types/ipc-policy";

import { WorkspacePicker } from "./WorkspacePicker";

function makePolicy(workspaceTrust: SecurityPolicyDto["workspaceTrust"]): SecurityPolicyDto {
  return {
    defaultMode: "auto_edit",
    protectedPaths: ["**/.env"],
    defaultProtectedPaths: ["**/.env"],
    workspaceTrust,
  };
}

function deferred<T>() {
  let resolve!: (value: T) => void;
  let reject!: (reason?: unknown) => void;
  const promise = new Promise<T>((res, rej) => {
    resolve = res;
    reject = rej;
  });
  return { promise, resolve, reject };
}

describe("WorkspacePicker 内容信任态展示与胶囊切换", () => {
  it("securityPolicy 为 null 加载态时禁用开关并展示读取提示，绝不误判为未确认", async () => {
    const user = userEvent.setup({ delay: null });
    render(
      <WorkspacePicker
        isDesktop
        workspaceRoot="/repo/app"
        recentWorkspaces={["/repo/app"]}
        disabled={false}
        saving={false}
        error={null}
        securityPolicy={null}
        onPickDirectory={vi.fn(async () => false)}
        onClearWorkspace={vi.fn(async () => true)}
        onClearError={vi.fn()}
        onSetContentTrust={vi.fn()}
      />,
    );

    await user.click(screen.getByRole("button", { name: "当前工作区：/repo/app" }));
    const dialog = screen.getByRole("dialog", { name: "会话工作区" });
    expect(within(dialog).getByText("正在读取状态…")).toBeVisible();
    const toggle = within(dialog).getByRole("switch", { name: "信任工作区内容：app" });
    expect(toggle).toBeDisabled();
    expect(toggle).toHaveAttribute("aria-checked", "false");
  });

  it("通过 Windows 等价路径识别已信任态并支持一键切换，失败时回滚乐观状态并内联报错", async () => {
    const user = userEvent.setup({ delay: null });
    const policy = makePolicy({
      "C:\\Users\\Demo\\Repo": {
        commandPrefixes: [],
        extraDirs: [],
        allowedTools: [],
        contentTrust: "trusted",
      },
    });
    const pending = deferred<SecurityPolicyDto>();
    const onSetContentTrust = vi.fn().mockReturnValueOnce(pending.promise);

    render(
      <WorkspacePicker
        isDesktop
        workspaceRoot="c:/users/demo/repo/"
        recentWorkspaces={["c:/users/demo/repo/"]}
        disabled={false}
        saving={false}
        error={null}
        securityPolicy={policy}
        onPickDirectory={vi.fn(async () => false)}
        onClearWorkspace={vi.fn(async () => true)}
        onClearError={vi.fn()}
        onSetContentTrust={onSetContentTrust}
      />,
    );

    await user.click(screen.getByRole("button", { name: "当前工作区：c:/users/demo/repo/" }));
    const dialog = screen.getByRole("dialog", { name: "会话工作区" });
    expect(within(dialog).getByText("已信任")).toBeVisible();
    const toggle = within(dialog).getByRole("switch", { name: "信任工作区内容：repo" });
    expect(toggle).toHaveAttribute("aria-checked", "true");

    await user.click(toggle);
    expect(onSetContentTrust).toHaveBeenCalledWith({
      workspaceRoot: "c:/users/demo/repo/",
      decision: "untrusted",
    });
    expect(toggle).toHaveAttribute("aria-checked", "false");
    expect(within(dialog).getByText("暂不信任")).toBeVisible();

    await act(async () => {
      pending.reject({ code: "STORAGE_ERROR", message: "更新信任态失败", retryable: true });
    });

    expect(await within(dialog).findByRole("alert")).toHaveTextContent("更新信任态失败");
    expect(toggle).toHaveAttribute("aria-checked", "true");
    expect(within(dialog).getByText("已信任")).toBeVisible();
  });
});
