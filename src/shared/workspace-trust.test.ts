// @vitest-environment node
import { describe, expect, it } from "vitest";

import { areWorkspacePathsEquivalent } from "@/lib/workspace-path";
import type { SecurityPolicyDto } from "@/types/ipc-policy";

import { formatContentTrustLabel, resolveWorkspaceContentTrust } from "./workspace-trust";

function makePolicy(workspaceTrust: SecurityPolicyDto["workspaceTrust"]): SecurityPolicyDto {
  return {
    defaultMode: "auto_edit",
    protectedPaths: ["**/.env"],
    defaultProtectedPaths: ["**/.env"],
    workspaceTrust,
  };
}

describe("workspace-trust 路径归并与内容信任解析", () => {
  it("Windows 盘符路径按大小写无关、斜杠与逐字前缀归一化，POSIX 保留大小写区分", () => {
    expect(areWorkspacePathsEquivalent("C:\\Repo\\App\\", "c:/repo/app")).toBe(true);
    expect(areWorkspacePathsEquivalent("\\\\?\\C:\\Repo\\App", "c:/repo/app/")).toBe(true);
    expect(areWorkspacePathsEquivalent("C:\\", "c:/")).toBe(true);
    expect(areWorkspacePathsEquivalent("/repo/app/", "/repo/app")).toBe(true);
    expect(areWorkspacePathsEquivalent("/Repo/App", "/repo/app")).toBe(false);
    expect(areWorkspacePathsEquivalent("\\\\?\\UNC\\server\\share", "c:/repo")).toBe(false);
    expect(areWorkspacePathsEquivalent("", "")).toBe(false);
  });

  it("policy 为 null 或未定义时返回 loading，绝不误判为 undecided", () => {
    expect(resolveWorkspaceContentTrust(null, "/repo/app")).toEqual({ status: "loading" });
    expect(resolveWorkspaceContentTrust(undefined, "C:\\repo\\app")).toEqual({ status: "loading" });
    expect(resolveWorkspaceContentTrust(makePolicy({}), null)).toEqual({ status: "none" });
    expect(resolveWorkspaceContentTrust(makePolicy({}), "   ")).toEqual({ status: "none" });
  });

  it("等价工作区键存在多条时遵循 fail-closed 优先 untrusted，已有条目缺失 contentTrust 时为 undecided", () => {
    const trustedPolicy = makePolicy({
      "C:\\Repo\\App": {
        commandPrefixes: [],
        extraDirs: [],
        allowedTools: [],
        contentTrust: "trusted",
      },
    });
    expect(resolveWorkspaceContentTrust(trustedPolicy, "\\\\?\\c:/repo/app/")).toEqual({
      status: "trusted",
      workspaceKey: "C:\\Repo\\App",
    });

    const conflictPolicy = makePolicy({
      "C:\\Repo\\App": {
        commandPrefixes: [],
        extraDirs: [],
        allowedTools: [],
        contentTrust: "trusted",
      },
      "c:/repo/app": {
        commandPrefixes: [],
        extraDirs: [],
        allowedTools: [],
        contentTrust: "untrusted",
      },
    });
    expect(resolveWorkspaceContentTrust(conflictPolicy, "C:/Repo/App")).toEqual({
      status: "untrusted",
      workspaceKey: "c:/repo/app",
    });

    const partialPolicy = makePolicy({
      "/repo/legacy": {
        commandPrefixes: [{ shell: "zsh", prefix: ["git", "status"] }],
        extraDirs: [],
        allowedTools: [],
      },
    });
    expect(resolveWorkspaceContentTrust(partialPolicy, "/repo/legacy/")).toEqual({
      status: "undecided",
    });
  });

  it("formatContentTrustLabel 覆盖三态标签", () => {
    expect(formatContentTrustLabel("trusted")).toBe("已信任");
    expect(formatContentTrustLabel("untrusted")).toBe("暂不信任");
    expect(formatContentTrustLabel(undefined)).toBe("未确认");
  });
});
