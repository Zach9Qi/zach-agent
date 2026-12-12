// 与 crates/agent-runtime/src/dto/policy.rs（serde camelCase）及 ADR-0028 对齐的安全策略与工作区信任 IPC DTO。

import type { ApprovalMode, PathAccessKind } from "./ipc-common";
import type { TerminalShellKind } from "./ipc-terminal";

export interface CommandPrefixRuleDto {
  shell: TerminalShellKind;
  prefix: string[];
}

export interface WorkspaceExtraDirDto {
  canonicalDir: string;
  access: PathAccessKind;
}

export interface WorkspaceTrustEntryDto {
  commandPrefixes: CommandPrefixRuleDto[];
  extraDirs: WorkspaceExtraDirDto[];
  allowedTools: string[];
}

export interface SecurityPolicyDto {
  defaultMode: ApprovalMode;
  protectedPaths: string[];
  defaultProtectedPaths: string[];
  workspaceTrust: Record<string, WorkspaceTrustEntryDto>;
}

export interface SaveSecurityPolicyInput {
  defaultMode: ApprovalMode;
  protectedPaths: string[];
}

export type RevokeTrustTarget =
  | { kind: "all" }
  | { kind: "command_prefix"; shell: TerminalShellKind; prefix: string[] }
  | { kind: "extra_dir"; canonicalDir: string }
  | { kind: "tool"; toolName: string };

export interface RevokeWorkspaceTrustInput {
  workspaceKey: string;
  target: RevokeTrustTarget;
}
