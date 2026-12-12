import { act, fireEvent, screen, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { describe, expect, it, vi } from "vitest";

import type {
  RevokeWorkspaceTrustInput,
  SaveSecurityPolicyInput,
  SecurityPolicyDto,
} from "@/types/ipc-policy";

import { SettingsView } from "./SettingsView";
import {
  applyMockWorkspaceTrustRevoke,
  basePolicy,
  baseStatus,
  buildSettingsProps,
  pasteInto,
  renderSettings,
} from "./tests/settings-harness.test.helper";

function createControlledSecurityHarness(initialPolicy: SecurityPolicyDto) {
  let currentPolicy = initialPolicy;
  const savedPolicies: SaveSecurityPolicyInput[] = [];
  const revokedInputs: RevokeWorkspaceTrustInput[] = [];
  const rerenderHolder: { current: (next: SecurityPolicyDto) => void } = {
    current: () => undefined,
  };

  let nextSaveMode:
    | { kind: "resolve" }
    | { kind: "reject"; message: string }
    | { kind: "defer" } = { kind: "resolve" };
  let nextRevokeMode:
    | { kind: "resolve" }
    | { kind: "reject"; message: string }
    | { kind: "defer" } = { kind: "resolve" };
  const deferredSaves: Array<{
    input: SaveSecurityPolicyInput;
    resolve: () => void;
    reject: (err: unknown) => void;
  }> = [];
  const deferredRevokes: Array<{
    input: RevokeWorkspaceTrustInput;
    resolve: () => void;
    reject: (err: unknown) => void;
  }> = [];

  const onSaveSecurityPolicy = vi.fn(async (input: SaveSecurityPolicyInput) => {
    savedPolicies.push(input);
    const mode = nextSaveMode;
    if (mode.kind === "reject") {
      nextSaveMode = { kind: "resolve" };
      throw { code: "INTERNAL_ERROR", message: mode.message, retryable: true };
    }
    if (mode.kind === "defer") {
      return new Promise<void>((resolve, reject) => {
        deferredSaves.push({
          input,
          resolve: () => {
            currentPolicy = { ...currentPolicy, ...input };
            rerenderHolder.current(currentPolicy);
            resolve();
          },
          reject: (err) => {
            reject(err);
          },
        });
      });
    }
    currentPolicy = { ...currentPolicy, ...input };
    rerenderHolder.current(currentPolicy);
  });

  const onRevokeWorkspaceTrust = vi.fn(async (input: RevokeWorkspaceTrustInput) => {
    revokedInputs.push(input);
    const mode = nextRevokeMode;
    if (mode.kind === "reject") {
      nextRevokeMode = { kind: "resolve" };
      throw { code: "STORAGE_ERROR", message: mode.message, retryable: true };
    }
    if (mode.kind === "defer") {
      return new Promise<SecurityPolicyDto>((resolve, reject) => {
        deferredRevokes.push({
          input,
          resolve: () => {
            currentPolicy = applyMockWorkspaceTrustRevoke(currentPolicy, input);
            rerenderHolder.current(currentPolicy);
            resolve(currentPolicy);
          },
          reject,
        });
      });
    }
    currentPolicy = applyMockWorkspaceTrustRevoke(currentPolicy, input);
    rerenderHolder.current(currentPolicy);
    return currentPolicy;
  });

  const rendered = renderSettings({
    initialTab: "security",
    securityPolicy: currentPolicy,
    onSaveSecurityPolicy,
    onRevokeWorkspaceTrust,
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
      onRevokeWorkspaceTrust,
      aboutSlot: null,
    }).props;
    rendered.rerender(<SettingsView {...base} />);
  };

  return {
    savedPolicies,
    revokedInputs,
    deferredSaves,
    deferredRevokes,
    getPolicy() {
      return currentPolicy;
    },
    setNextSaveReject(message: string) {
      nextSaveMode = { kind: "reject", message };
    },
    setNextSaveDefer() {
      nextSaveMode = { kind: "defer" };
    },
    setNextSaveResolve() {
      nextSaveMode = { kind: "resolve" };
    },
    setNextRevokeReject(message: string) {
      nextRevokeMode = { kind: "reject", message };
    },
    setNextRevokeDefer() {
      nextRevokeMode = { kind: "defer" };
    },
    setNextRevokeResolve() {
      nextRevokeMode = { kind: "resolve" };
    },
  };
}

describe("SettingsView 安全与权限：三分组、串行回滚与工作区持久信任", () => {
  it("默认权限模式支持即时保存、并发变更串行化与失败回滚内联报错", async () => {
    const user = userEvent.setup({ delay: null });
    const harness = createControlledSecurityHarness(basePolicy);

    expect(screen.queryByRole("button", { name: "保存安全策略" })).toBeNull();
    expect(screen.getByRole("group", { name: "默认权限模式" })).toBeVisible();
    expect(screen.getByRole("group", { name: "敏感文件保护" })).toBeVisible();
    expect(screen.getByRole("group", { name: "工作区持久信任" })).toBeVisible();

    const modeGroup = screen.getByRole("radiogroup", { name: "新会话默认权限模式" });
    expect(within(modeGroup).getByRole("radio", { name: "标准协作" })).toHaveAttribute(
      "aria-checked",
      "true",
    );

    // 挂起第 1 次模式切换请求，期间追加保护路径：第 1 次完成后第 2 次自动串行合并最新草稿。
    harness.setNextSaveDefer();
    await user.click(within(modeGroup).getByRole("radio", { name: "仅查看" }));
    expect(within(modeGroup).getByRole("radio", { name: "仅查看" })).toHaveAttribute(
      "aria-checked",
      "true",
    );
    expect(harness.savedPolicies).toHaveLength(1);
    expect(harness.savedPolicies[0]?.defaultMode).toBe("read_only");

    harness.setNextSaveResolve();
    await pasteInto(user, screen.getByLabelText("新增敏感文件保护路径"), "**/*.secret");
    await user.click(screen.getByRole("button", { name: "添加" }));
    // 第 1 次仍在途时不得并发发出第 2 次 IPC。
    expect(harness.savedPolicies).toHaveLength(1);

    await act(async () => {
      harness.deferredSaves[0]?.resolve();
    });

    await vi.waitFor(() => {
      expect(harness.savedPolicies).toHaveLength(2);
    });
    expect(harness.savedPolicies[1]).toEqual({
      defaultMode: "read_only",
      protectedPaths: ["**/.env", "**/.env.*", "**/*.pem", "**/*.secret"],
    });

    // 失败自动回滚到上一次已提交值，并内联报错。
    harness.setNextSaveReject("默认模式保存失败");
    await user.click(within(modeGroup).getByRole("radio", { name: "完全自主" }));
    await vi.waitFor(() => {
      expect(screen.getByRole("alert")).toHaveTextContent("默认模式保存失败");
    });
    expect(within(modeGroup).getByRole("radio", { name: "仅查看" })).toHaveAttribute(
      "aria-checked",
      "true",
    );
  });

  it("敏感文件保护支持事实边界提示、增删、IME 回车防护、去重、失败回滚与恢复默认 9 项基线", async () => {
    const user = userEvent.setup({ delay: null });
    const harness = createControlledSecurityHarness(basePolicy);

    expect(
      screen.getByText("任何权限模式下均禁止读写命中以下模式的文件，高危破坏性命令始终拦截。"),
    ).toBeVisible();

    const pathInput = screen.getByLabelText("新增敏感文件保护路径");
    const pathList = screen.getByRole("list", { name: "敏感文件保护路径列表" });
    expect(within(pathList).getAllByRole("listitem")).toHaveLength(3);

    // IME 合成中按 Enter 不误提交；正常 Enter 提交；重复项不重复写盘。
    await pasteInto(user, pathInput, "**/*.secret");
    fireEvent.keyDown(pathInput, { key: "Enter", isComposing: true });
    expect(pathInput).toHaveValue("**/*.secret");
    expect(harness.savedPolicies).toHaveLength(0);

    fireEvent.keyDown(pathInput, { key: "Enter", isComposing: false });
    await vi.waitFor(() => {
      expect(within(pathList).getByText("**/*.secret")).toBeInTheDocument();
    });
    expect(pathInput).toHaveValue("");

    await pasteInto(user, pathInput, "**/.env");
    await user.click(screen.getByRole("button", { name: "添加" }));
    expect(harness.savedPolicies).toHaveLength(1);

    // 移除单条，随后点击“恢复默认”恢复 9 项基线。
    await user.click(screen.getByRole("button", { name: "移除保护路径 **/*.secret" }));
    expect(within(pathList).queryByText("**/*.secret")).toBeNull();

    await user.click(screen.getByRole("button", { name: "恢复默认" }));
    expect(within(pathList).getAllByRole("listitem")).toHaveLength(9);

    // 添加失败自动回滚并报错；所有 save_security_policy 载荷绝不包含 workspaceTrust。
    harness.setNextSaveReject("持久化落盘失败");
    await pasteInto(user, pathInput, "**/*.bad");
    await user.click(screen.getByRole("button", { name: "添加" }));
    await vi.waitFor(() => {
      expect(screen.getByRole("alert")).toHaveTextContent("持久化落盘失败");
    });
    expect(within(pathList).queryByText("**/*.bad")).toBeNull();
    for (const payload of harness.savedPolicies) {
      expect("workspaceTrust" in payload).toBe(false);
    }
  });

  it("工作区持久信任按路径分组展示三类信任项，支持单条撤销、整组清空、搜索过滤与报错保护", async () => {
    const user = userEvent.setup({ delay: null });
    const policyWithTrust: SecurityPolicyDto = {
      ...basePolicy,
      workspaceTrust: {
        "/repo/demo": {
          commandPrefixes: [
            { shell: "gitBash", prefix: ["git", "status"] },
            { shell: "pwsh", prefix: ["cargo", "test"] },
          ],
          extraDirs: [
            { canonicalDir: "/opt/readonly-docs", access: "read" },
            { canonicalDir: "/opt/shared-build", access: "write" },
          ],
          allowedTools: ["mcp_slack_post"],
        },
        "/repo/other": {
          commandPrefixes: [],
          extraDirs: [],
          allowedTools: ["plugin_web_fetch"],
        },
      },
    };
    const harness = createControlledSecurityHarness(policyWithTrust);

    const demoRegion = screen.getByRole("region", { name: "/repo/demo" });
    const otherRegion = screen.getByRole("region", { name: "/repo/other" });

    expect(within(demoRegion).getByText("Git Bash")).toBeVisible();
    expect(within(demoRegion).getByText("git status")).toBeVisible();
    expect(within(demoRegion).getByText("PowerShell 7")).toBeVisible();
    expect(within(demoRegion).getByText("cargo test")).toBeVisible();
    expect(within(demoRegion).getByText("/opt/readonly-docs")).toBeVisible();
    expect(within(demoRegion).getByText("只读")).toBeVisible();
    expect(within(demoRegion).getByText("/opt/shared-build")).toBeVisible();
    expect(within(demoRegion).getByText("读写")).toBeVisible();
    expect(within(demoRegion).getByText("mcp_slack_post")).toBeVisible();
    expect(within(otherRegion).getByText("plugin_web_fetch")).toBeVisible();

    // 撤销失败时报错且不误删条目。
    harness.setNextRevokeReject("撤销权限写盘失败");
    await user.click(within(demoRegion).getByRole("button", { name: "撤销外部工具 mcp_slack_post" }));
    await vi.waitFor(() => {
      expect(screen.getByRole("alert")).toHaveTextContent("撤销权限写盘失败");
    });
    expect(within(demoRegion).getByText("mcp_slack_post")).toBeVisible();

    // 单条撤销三类目标：command_prefix / extra_dir / tool。
    await user.click(
      within(demoRegion).getByRole("button", { name: "撤销命令前缀 Git Bash git status" }),
    );
    await user.click(
      within(demoRegion).getByRole("button", { name: "撤销额外目录 /opt/readonly-docs" }),
    );
    await user.click(
      within(demoRegion).getByRole("button", { name: "撤销外部工具 mcp_slack_post" }),
    );
    expect(within(demoRegion).queryByText("git status")).toBeNull();
    expect(within(demoRegion).queryByText("/opt/readonly-docs")).toBeNull();
    expect(within(demoRegion).queryByText("mcp_slack_post")).toBeNull();
    expect(within(demoRegion).getByText("cargo test")).toBeVisible();
    expect(within(demoRegion).getByText("/opt/shared-build")).toBeVisible();

    // 搜索仅命中 /repo/other 时自动收敛过滤，清除搜索后恢复。
    const searchInput = screen.getByRole("searchbox", { name: "搜索设置" });
    await pasteInto(user, searchInput, "plugin_web_fetch");
    expect(screen.queryByRole("region", { name: "/repo/demo" })).toBeNull();
    expect(screen.getByRole("region", { name: "/repo/other" })).toBeVisible();
    await user.clear(searchInput);
    await user.click(screen.getByRole("tab", { name: "安全与权限" }));

    // 整组清空两个工作区后展现空态，全过程绝不走 save_security_policy。
    await user.click(within(screen.getByRole("region", { name: "/repo/demo" })).getByRole("button", { name: "清空" }));
    await user.click(within(screen.getByRole("region", { name: "/repo/other" })).getByRole("button", { name: "清空" }));
    expect(screen.getByText("暂无工作区持久信任")).toBeVisible();
    expect(harness.savedPolicies).toHaveLength(0);
    expect(harness.revokedInputs).toEqual([
      { workspaceKey: "/repo/demo", target: { kind: "tool", toolName: "mcp_slack_post" } },
      {
        workspaceKey: "/repo/demo",
        target: { kind: "command_prefix", shell: "gitBash", prefix: ["git", "status"] },
      },
      {
        workspaceKey: "/repo/demo",
        target: { kind: "extra_dir", canonicalDir: "/opt/readonly-docs" },
      },
      { workspaceKey: "/repo/demo", target: { kind: "tool", toolName: "mcp_slack_post" } },
      { workspaceKey: "/repo/demo", target: { kind: "all" } },
      { workspaceKey: "/repo/other", target: { kind: "all" } },
    ]);
  });

  it("保存策略与撤销工作区信任跨操作串行化，且前序路径校验失败不污染后续模式切换", async () => {
    const user = userEvent.setup({ delay: null });
    const harness = createControlledSecurityHarness({
      ...basePolicy,
      workspaceTrust: {
        "/repo/demo": {
          commandPrefixes: [{ shell: "gitBash", prefix: ["git", "status"] }],
          extraDirs: [],
          allowedTools: [],
        },
      },
    });

    const modeGroup = screen.getByRole("radiogroup", { name: "新会话默认权限模式" });
    const modeSection = modeGroup.closest('[data-security-group="mode"]');
    const protectedSection = screen
      .getByRole("group", { name: "敏感文件保护" })
      .closest('[data-security-group="protected-paths"]');
    expect(modeSection).not.toBeNull();
    expect(protectedSection).not.toBeNull();
    if (!(modeSection instanceof HTMLElement) || !(protectedSection instanceof HTMLElement)) {
      throw new Error("缺少安全分组容器");
    }

    // 场景 1：先切换默认模式并挂起保存，期间点击清空工作区；必须等模式保存完成后再发出 revoke_workspace_trust。
    harness.setNextSaveDefer();
    await user.click(within(modeGroup).getByRole("radio", { name: "仅查看" }));
    expect(harness.savedPolicies).toHaveLength(1);
    expect(harness.revokedInputs).toHaveLength(0);

    harness.setNextRevokeDefer();
    await user.click(within(screen.getByRole("region", { name: "/repo/demo" })).getByRole("button", { name: "清空" }));
    expect(harness.revokedInputs).toHaveLength(0);

    await act(async () => {
      harness.deferredSaves[0]?.resolve();
    });
    await vi.waitFor(() => {
      expect(harness.revokedInputs).toHaveLength(1);
    });

    // 反向交错：挂起 revoke_workspace_trust 期间再切回“完全自主”，必须等撤销完成后再发 save_security_policy。
    harness.setNextSaveResolve();
    await user.click(within(modeGroup).getByRole("radio", { name: "完全自主" }));
    expect(harness.savedPolicies).toHaveLength(1);

    await act(async () => {
      harness.deferredRevokes[0]?.resolve();
    });
    await vi.waitFor(() => {
      expect(harness.savedPolicies).toHaveLength(2);
    });
    expect(harness.getPolicy().defaultMode).toBe("full_auto");
    expect(harness.getPolicy().workspaceTrust).toEqual({});

    // 场景 2：前序敏感文件保护新增失败时，不污染队列中后续合法的模式切换，且错误仅保留在敏感文件保护分组下。
    harness.setNextSaveDefer();
    await pasteInto(user, screen.getByLabelText("新增敏感文件保护路径"), "**/*.bad-ctrl");
    await user.click(screen.getByRole("button", { name: "添加" }));
    expect(harness.savedPolicies).toHaveLength(3);

    harness.setNextSaveResolve();
    await user.click(within(modeGroup).getByRole("radio", { name: "标准协作" }));
    expect(harness.savedPolicies).toHaveLength(3);

    await act(async () => {
      harness.deferredSaves[1]?.reject({
        code: "INVALID_INPUT",
        message: "受保护路径模式不能包含控制字符",
        retryable: false,
      });
    });

    await vi.waitFor(() => {
      expect(harness.savedPolicies).toHaveLength(4);
    });
    expect(harness.savedPolicies[3]).toEqual({
      defaultMode: "auto_edit",
      protectedPaths: basePolicy.protectedPaths,
    });
    expect(within(protectedSection).getByRole("alert")).toHaveTextContent(
      "受保护路径模式不能包含控制字符",
    );
    expect(within(modeSection).queryByRole("alert")).toBeNull();
    expect(within(modeGroup).getByRole("radio", { name: "标准协作" })).toHaveAttribute(
      "aria-checked",
      "true",
    );
    expect(
      within(screen.getByRole("list", { name: "敏感文件保护路径列表" })).queryByText(
        "**/*.bad-ctrl",
      ),
    ).toBeNull();
  });
});
