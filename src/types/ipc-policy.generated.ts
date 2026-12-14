// 由 `bun run ipc:sync` 从 crates/runtime-dto 自动生成，不要手改。

import type { ApprovalMode, PathAccessKind } from "./ipc-common.generated";
import type { TerminalShellKind } from "./ipc-terminal.generated";

export type CommandPrefixRuleDto = { shell: TerminalShellKind; prefix: Array<string> };

export type RevokeTrustTarget =
  | { "kind": "all" }
  | { "kind": "command_prefix"; shell: TerminalShellKind; prefix: Array<string> }
  | { "kind": "extra_dir"; canonicalDir: string }
  | { "kind": "tool"; toolName: string }
  | { "kind": "content_trust" };

export type RevokeWorkspaceTrustInput = { workspaceKey: string; target: RevokeTrustTarget };

export type SaveSecurityPolicyInput = { defaultMode: ApprovalMode; protectedPaths: Array<string> };

export type SecurityPolicyDto = {
  defaultMode: ApprovalMode;
  protectedPaths: Array<string>;
  defaultProtectedPaths: Array<string>;
  workspaceTrust: Record<string, WorkspaceTrustEntryDto>;
};

export type SetWorkspaceContentTrustInput = { workspaceRoot: string; decision: WorkspaceContentTrust };

export type WorkspaceContentTrust = "trusted" | "untrusted";

export type WorkspaceExtraDirDto = { canonicalDir: string; access: PathAccessKind };

export type WorkspaceTrustEntryDto = {
  commandPrefixes: Array<CommandPrefixRuleDto>;
  extraDirs: Array<WorkspaceExtraDirDto>;
  allowedTools: Array<string>;
  contentTrust?: WorkspaceContentTrust;
};
