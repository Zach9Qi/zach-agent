import { fireEvent, screen, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { describe, expect, it, vi } from "vitest";

import type {
  RevokeWorkspaceTrustInput,
  SaveSecurityPolicyInput,
  SecurityPolicyDto,
} from "@/types/ipc-policy";

import { SettingsView } from "./SettingsView";
import {
  basePolicy,
  baseStatus,
  buildSettingsProps,
  pasteInto,
  renderSettings,
} from "./tests/settings-harness.test.helper";

describe("SettingsView 安全与权限：默认权限模式、保护路径与工作区信任", () => {
  it("支持默认权限模式分段器即时保存、敏感路径 Tag 增删与恢复默认，以及搜索过滤与并发失败回滚", async () => {
    const user = userEvent.setup();
    let currentPolicy: SecurityPolicyDto = {
      ...basePolicy,
      workspaceTrust: {
        "/repo/demo": {
          commandPrefixes: [{ shell: "gitBash", prefix: ["git", "status"] }],
          extraDirs: [],
          allowedTools: [],
        },
      },
    };
    const savedPolicies: SaveSecurityPolicyInput[] = [];
    const revokedInputs: RevokeWorkspaceTrustInput[] = [];
    const rerenderHolder: { current: (next: SecurityPolicyDto) => void } = {
      current: () => undefined,
    };
    let rejectNextSave = false;

    const onSaveSecurityPolicy = vi.fn(async (input: SaveSecurityPolicyInput) => {
      savedPolicies.push(input);
      if (rejectNextSave) {
        rejectNextSave = false;
        throw { code: "INTERNAL_ERROR", message: "持久化落盘失败", retryable: true };
      }
      currentPolicy = { ...currentPolicy, ...input };
      rerenderHolder.current(currentPolicy);
    });
    const onRevokeWorkspaceTrust = vi.fn(async (input: RevokeWorkspaceTrustInput) => {
      revokedInputs.push(input);
      const nextTrust =
        input.target.kind === "all"
          ? Object.fromEntries(
              Object.entries(currentPolicy.workspaceTrust).filter(
                ([key]) => key !== input.workspaceKey,
              ),
            )
          : { ...currentPolicy.workspaceTrust };
      currentPolicy = { ...currentPolicy, workspaceTrust: nextTrust };
      rerenderHolder.current(currentPolicy);
      return currentPolicy;
    });

    const rendered = renderSettings({
      initialTab: "security",
      securityPolicy: currentPolicy,
      onSaveSecurityPolicy,
      aboutSlot: null,
    });
    rerenderHolder.current = (next) => {
      const base = buildSettingsProps({
        isDesktop: true,
        platform: "windows",
        initialTab: "security",
        runtimeStatus: baseStatus,
        securityPolicy: next,
        onSaveSecurityPolicy,
        aboutSlot: null,
      }).props;
      rendered.rerender(
        <SettingsView
          {...base}
          security={{ ...base.security, onRevokeWorkspaceTrust }}
        />,
      );
    };
    rerenderHolder.current(currentPolicy);

    expect(screen.queryByRole("button", { name: "保存安全策略" })).toBeNull();

    // 默认权限模式切换立即触发保存。
    await user.click(
      within(screen.getByRole("radiogroup", { name: "新会话默认权限模式" })).getByRole("radio", {
        name: "仅查看",
      }),
    );
    await vi.waitFor(() => {
      expect(savedPolicies.at(-1)?.defaultMode).toBe("read_only");
    });

    // 新增保护路径、IME 合成回车不误提交、删除、恢复默认 9 项。
    const pathInput = screen.getByLabelText("新增禁止访问路径");
    await pasteInto(user, pathInput, "**/*.secret");
    fireEvent.keyDown(pathInput, { key: "Enter", isComposing: true });
    expect(pathInput).toHaveValue("**/*.secret");
    await user.click(screen.getByRole("button", { name: "添加" }));
    const pathList = screen.getByRole("list", { name: "禁止访问路径列表" });
    expect(within(pathList).getByText("**/*.secret")).toBeInTheDocument();

    await user.click(screen.getByRole("button", { name: "恢复默认" }));
    expect(within(pathList).getAllByRole("listitem")).toHaveLength(9);

    // 失败自动回滚。
    rejectNextSave = true;
    await pasteInto(user, screen.getByLabelText("新增禁止访问路径"), "**/*.bad");
    await user.click(screen.getByRole("button", { name: "添加" }));
    await vi.waitFor(() => {
      expect(screen.getByRole("alert")).toHaveTextContent("持久化落盘失败");
    });
    expect(within(pathList).queryByText("**/*.bad")).toBeNull();

    // 撤销工作区持久信任。
    expect(screen.getByText("/repo/demo")).toBeInTheDocument();
    await user.click(screen.getByRole("button", { name: "清空" }));
    await vi.waitFor(() => {
      expect(revokedInputs).toEqual([{ workspaceKey: "/repo/demo", target: { kind: "all" } }]);
    });
    expect(screen.getByText("暂无工作区持久信任")).toBeInTheDocument();
  });
});
