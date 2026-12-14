import type { SegmentedOption } from "@/lib/ui/segmented-control";
import type { ApprovalMode, PathAccessKind } from "@/types/ipc-common";
import type { RevokeWorkspaceTrustInput, SaveSecurityPolicyInput } from "@/types/ipc-policy";
import type { TerminalShellKind } from "@/types/ipc-terminal";

export const DEFAULT_APPROVAL_MODE: ApprovalMode = "auto_edit";

export const APPROVAL_MODE_OPTIONS: readonly SegmentedOption<ApprovalMode>[] = [
  { value: "read_only", label: "仅查看" },
  { value: "auto_edit", label: "标准协作" },
  { value: "full_auto", label: "完全自主" },
];

export type SecurityPolicyMutation =
  | { kind: "mode"; defaultMode: ApprovalMode }
  | { kind: "add_path"; pattern: string }
  | { kind: "remove_path"; pattern: string }
  | { kind: "reset_paths"; defaultPaths: readonly string[] }
  | { kind: "revoke_trust"; input: RevokeWorkspaceTrustInput };

export function applyPolicyMutation(
  base: SaveSecurityPolicyInput,
  mutation: SecurityPolicyMutation,
): SaveSecurityPolicyInput {
  switch (mutation.kind) {
    case "mode":
      return { ...base, defaultMode: mutation.defaultMode };
    case "add_path":
      if (base.protectedPaths.includes(mutation.pattern)) return base;
      return { ...base, protectedPaths: [...base.protectedPaths, mutation.pattern] };
    case "remove_path":
      return {
        ...base,
        protectedPaths: base.protectedPaths.filter((item) => item !== mutation.pattern),
      };
    case "reset_paths":
      return { ...base, protectedPaths: [...mutation.defaultPaths] };
    case "revoke_trust":
      return base;
  }
}

export function foldPolicyMutations(
  base: SaveSecurityPolicyInput,
  mutations: readonly SecurityPolicyMutation[],
): SaveSecurityPolicyInput {
  let current = base;
  for (const mutation of mutations) {
    current = applyPolicyMutation(current, mutation);
  }
  return current;
}

const SHELL_DISPLAY_LABELS: Readonly<Record<TerminalShellKind, string>> = {
  pwsh: "PowerShell 7",
  windowsPowerShell: "Windows PowerShell 5.1",
  gitBash: "Git Bash",
  bash: "bash",
  zsh: "zsh",
  sh: "/bin/sh",
};

export function formatShellDisplayLabel(shell: TerminalShellKind): string {
  return SHELL_DISPLAY_LABELS[shell];
}

const PATH_ACCESS_LABELS: Readonly<Record<PathAccessKind, string>> = {
  read: "只读",
  write: "读写",
};

export function formatPathAccessLabel(access: PathAccessKind): string {
  return PATH_ACCESS_LABELS[access];
}

export function formatRevokeTargetKey(input: RevokeWorkspaceTrustInput): string {
  switch (input.target.kind) {
    case "all":
      return `${input.workspaceKey}:all`;
    case "command_prefix":
      return `${input.workspaceKey}:cmd:${input.target.shell}:${input.target.prefix.join(" ")}`;
    case "extra_dir":
      return `${input.workspaceKey}:dir:${input.target.canonicalDir}`;
    case "tool":
      return `${input.workspaceKey}:tool:${input.target.toolName}`;
    case "content_trust":
      return `${input.workspaceKey}:content_trust`;
  }
}
