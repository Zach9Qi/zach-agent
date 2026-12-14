import { areWorkspacePathsEquivalent } from "@/lib/workspace-path";
import type { SecurityPolicyDto, WorkspaceContentTrust } from "@/types/ipc-policy";

export type WorkspaceContentTrustStatus =
  | { status: "loading" }
  | { status: "none" }
  | { status: "undecided" }
  | { status: "trusted"; workspaceKey: string }
  | { status: "untrusted"; workspaceKey: string };

/**
 * 解析当前工作区的内容信任态；
 * `policy === null | undefined` 一律返回 `loading`（绝不误判为 `undecided`），
 * 多条等价路径并存时遵循 fail-closed 优先返回 `untrusted`。
 */
export function resolveWorkspaceContentTrust(
  policy: SecurityPolicyDto | null | undefined,
  workspaceRoot: string | null,
): WorkspaceContentTrustStatus {
  if (workspaceRoot === null || workspaceRoot.trim() === "") {
    return { status: "none" };
  }
  if (policy === null || policy === undefined) {
    return { status: "loading" };
  }

  let trustedKey: string | null = null;
  for (const [workspaceKey, entry] of Object.entries(policy.workspaceTrust)) {
    if (!areWorkspacePathsEquivalent(workspaceKey, workspaceRoot)) continue;
    if (entry.contentTrust === "untrusted") {
      return { status: "untrusted", workspaceKey };
    }
    if (entry.contentTrust === "trusted" && trustedKey === null) {
      trustedKey = workspaceKey;
    }
  }

  if (trustedKey !== null) {
    return { status: "trusted", workspaceKey: trustedKey };
  }
  return { status: "undecided" };
}

export function formatContentTrustLabel(trust: WorkspaceContentTrust | undefined): string {
  switch (trust) {
    case "trusted":
      return "已信任";
    case "untrusted":
      return "暂不信任";
    default:
      return "未确认";
  }
}
