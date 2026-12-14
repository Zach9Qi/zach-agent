// @vitest-environment node
import { describe, expect, it } from "vitest";

import {
  APPROVAL_MODE_OPTIONS,
  applyPolicyMutation,
  DEFAULT_APPROVAL_MODE,
  foldPolicyMutations,
  foldWorkspaceTrustMutations,
  formatPathAccessLabel,
  formatRevokeTargetKey,
  formatShellDisplayLabel,
} from "./security-policy-draft";

describe("security-policy-draft 纯函数", () => {
  it("默认新会话审批模式为 auto_edit 并提供三档分段选项", () => {
    expect(DEFAULT_APPROVAL_MODE).toBe("auto_edit");
    expect(APPROVAL_MODE_OPTIONS).toEqual([
      { value: "read_only", label: "仅查看" },
      { value: "auto_edit", label: "标准协作" },
      { value: "full_auto", label: "完全自主" },
    ]);
  });

  it("shell 展示名与额外目录权限等级标签映射准确且覆盖全部枚举", () => {
    expect(formatShellDisplayLabel("pwsh")).toBe("PowerShell 7");
    expect(formatShellDisplayLabel("windowsPowerShell")).toBe("Windows PowerShell 5.1");
    expect(formatShellDisplayLabel("gitBash")).toBe("Git Bash");
    expect(formatShellDisplayLabel("bash")).toBe("bash");
    expect(formatShellDisplayLabel("zsh")).toBe("zsh");
    expect(formatShellDisplayLabel("sh")).toBe("/bin/sh");

    expect(formatPathAccessLabel("read")).toBe("只读");
    expect(formatPathAccessLabel("write")).toBe("读写");
  });

  it("formatRevokeTargetKey 为全部五类撤销目标生成唯一确定键", () => {
    expect(formatRevokeTargetKey({ workspaceKey: "/repo/a", target: { kind: "all" } })).toBe(
      "/repo/a:all",
    );
    expect(
      formatRevokeTargetKey({ workspaceKey: "/repo/a", target: { kind: "content_trust" } }),
    ).toBe("/repo/a:content_trust");
    expect(
      formatRevokeTargetKey({
        workspaceKey: "/repo/a",
        target: { kind: "command_prefix", shell: "gitBash", prefix: ["git", "status"] },
      }),
    ).toBe("/repo/a:cmd:gitBash:git status");
    expect(
      formatRevokeTargetKey({
        workspaceKey: "/repo/a",
        target: { kind: "extra_dir", canonicalDir: "/opt/docs" },
      }),
    ).toBe("/repo/a:dir:/opt/docs");
    expect(
      formatRevokeTargetKey({
        workspaceKey: "/repo/a",
        target: { kind: "tool", toolName: "mcp_fetch" },
      }),
    ).toBe("/repo/a:tool:mcp_fetch");
  });

  it("applyPolicyMutation 与 foldPolicyMutations 精确折叠三类变更且不重复插入已有路径", () => {
    const base = { defaultMode: "auto_edit" as const, protectedPaths: ["**/.env"] };
    const afterAddDup = applyPolicyMutation(base, { kind: "add_path", pattern: "**/.env" });
    expect(afterAddDup).toEqual(base);

    const folded = foldPolicyMutations(base, [
      { kind: "mode", defaultMode: "read_only" },
      { kind: "add_path", pattern: "**/*.secret" },
      { kind: "remove_path", pattern: "**/.env" },
    ]);
    expect(folded).toEqual({
      defaultMode: "read_only",
      protectedPaths: ["**/*.secret"],
    });

    const reset = applyPolicyMutation(folded, {
      kind: "reset_paths",
      defaultPaths: ["**/.env", "**/*.pem"],
    });
    expect(reset).toEqual({
      defaultMode: "read_only",
      protectedPaths: ["**/.env", "**/*.pem"],
    });
  });

  it("foldWorkspaceTrustMutations 归并等价路径更新 contentTrust 且保留既有规则", () => {
    const baseTrust = {
      "C:\\Repo\\Alpha": {
        commandPrefixes: [],
        extraDirs: [],
        allowedTools: ["mcp_fetch"],
        contentTrust: "untrusted" as const,
      },
    };
    const folded = foldWorkspaceTrustMutations(baseTrust, [
      {
        kind: "set_content_trust",
        input: { workspaceRoot: "c:/repo/alpha/", decision: "trusted" },
      },
      {
        kind: "set_content_trust",
        input: { workspaceRoot: "/repo/beta", decision: "untrusted" },
      },
    ]);
    expect(folded["C:\\Repo\\Alpha"]).toEqual({
      commandPrefixes: [],
      extraDirs: [],
      allowedTools: ["mcp_fetch"],
      contentTrust: "trusted",
    });
    expect(folded["/repo/beta"]).toEqual({
      commandPrefixes: [],
      extraDirs: [],
      allowedTools: [],
      contentTrust: "untrusted",
    });
    expect(
      applyPolicyMutation(
        { defaultMode: "auto_edit", protectedPaths: ["**/.env"] },
        { kind: "set_content_trust", input: { workspaceRoot: "/repo/beta", decision: "trusted" } },
      ),
    ).toEqual({ defaultMode: "auto_edit", protectedPaths: ["**/.env"] });
  });
});
