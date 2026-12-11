// 与 src-tauri/src/dto/policy.rs（serde camelCase）及 ADR-0013 对齐的安全策略 IPC DTO。

import type { ApprovalRiskLevel } from "./ipc-common";

export type BuiltinToolPolicyAction = "allow" | "ask" | "deny";

export interface BuiltinToolDefaultsDto {
  fileRead: BuiltinToolPolicyAction;
  fileList: BuiltinToolPolicyAction;
  fileWrite: BuiltinToolPolicyAction;
  fileEdit: BuiltinToolPolicyAction;
  terminalExec: BuiltinToolPolicyAction;
  terminalList: BuiltinToolPolicyAction;
  terminalRead: BuiltinToolPolicyAction;
  terminalReadUser: BuiltinToolPolicyAction;
  terminalInterrupt: BuiltinToolPolicyAction;
}

export type PolicyEffectKind = "allow" | "ask" | "deny";

export type WorkspaceBoundary = "inside_workspace" | "outside_workspace" | "any";

export interface CustomPolicyRuleDto {
  id: string;
  effect: PolicyEffectKind;
  riskLevel?: ApprovalRiskLevel;
  toolName?: string;
  workspaceBoundary: WorkspaceBoundary;
  pathPattern?: string;
  commandPattern?: string;
  reason: string;
}

export interface SecurityPolicyDto {
  builtinDefaults: BuiltinToolDefaultsDto;
  customRules: CustomPolicyRuleDto[];
  deniedPathPatterns: string[];
  defaultDeniedPathPatterns: string[];
  enableHighRiskCommandBaseline: boolean;
}

export interface SaveSecurityPolicyInput {
  builtinDefaults: BuiltinToolDefaultsDto;
  customRules: CustomPolicyRuleDto[];
  deniedPathPatterns: string[];
}
