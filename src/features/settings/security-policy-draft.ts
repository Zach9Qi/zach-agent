import type { SegmentedOption } from "@/lib/ui/segmented-control";
import { areWorkspacePathsEquivalent } from "@/lib/workspace-path";
import type { ApprovalMode, PathAccessKind } from "@/types/ipc-common";
import type {
  RevokeWorkspaceTrustInput,
  SaveSecurityPolicyInput,
  SetWorkspaceContentTrustInput,
  WorkspaceTrustEntryDto,
} from "@/types/ipc-policy";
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
  | { kind: "revoke_trust"; input: RevokeWorkspaceTrustInput }
  | { kind: "set_content_trust"; input: SetWorkspaceContentTrustInput };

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
    case "set_content_trust":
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

function applyWorkspaceTrustMutation(
  base: Readonly<Record<string, WorkspaceTrustEntryDto>>,
  mutation: SecurityPolicyMutation,
): Record<string, WorkspaceTrustEntryDto> {
  if (mutation.kind !== "set_content_trust") {
    return { ...base };
  }
  const rawRoot = mutation.input.workspaceRoot.trim();
  if (!rawRoot) return { ...base };
  const matchedKey = Object.keys(base).find((key) => areWorkspacePathsEquivalent(key, rawRoot));
  const targetKey = matchedKey ?? rawRoot;
  const existing = base[targetKey] ?? {
    commandPrefixes: [],
    extraDirs: [],
    allowedTools: [],
  };
  return {
    ...base,
    [targetKey]: {
      ...existing,
      contentTrust: mutation.input.decision,
    },
  };
}

export function foldWorkspaceTrustMutations(
  base: Readonly<Record<string, WorkspaceTrustEntryDto>>,
  mutations: readonly SecurityPolicyMutation[],
): Record<string, WorkspaceTrustEntryDto> {
  let current: Record<string, WorkspaceTrustEntryDto> = { ...base };
  for (const mutation of mutations) {
    current = applyWorkspaceTrustMutation(current, mutation);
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
