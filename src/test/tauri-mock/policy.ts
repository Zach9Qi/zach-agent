// 安全策略与工作区信任撤销的薄命令 stub。

import type { RevokeWorkspaceTrustInput, SaveSecurityPolicyInput, SecurityPolicyDto } from "../../types/ipc-policy";
import { cloneDto, invalidInput } from "./defaults";
import type { MockRuntimeContext } from "./types";

export function handleSaveSecurityPolicy(
  ctx: MockRuntimeContext,
  raw: (SaveSecurityPolicyInput & Record<string, unknown>) | undefined,
): Promise<SecurityPolicyDto> {
  if (!raw) return Promise.reject(invalidInput("缺少 input 参数"));
  ctx.policy = {
    ...ctx.policy,
    defaultMode: raw.defaultMode,
    protectedPaths: [...raw.protectedPaths],
  };
  return Promise.resolve(cloneDto(ctx.policy));
}

export function handleRevokeWorkspaceTrust(
  ctx: MockRuntimeContext,
  input: RevokeWorkspaceTrustInput | undefined,
): Promise<SecurityPolicyDto> {
  if (!input?.workspaceKey.trim()) {
    return Promise.reject(invalidInput("workspaceKey 不能为空"));
  }
  const entry = ctx.policy.workspaceTrust[input.workspaceKey];
  if (!entry) return Promise.resolve(cloneDto(ctx.policy));

  const nextTrust = cloneDto(ctx.policy.workspaceTrust);
  const target = input.target;
  if (target.kind === "all") {
    Reflect.deleteProperty(nextTrust, input.workspaceKey);
  } else {
    const nextEntry = nextTrust[input.workspaceKey];
    if (nextEntry) {
      if (target.kind === "command_prefix") {
        nextEntry.commandPrefixes = nextEntry.commandPrefixes.filter(
          (rule) =>
            !(
              rule.shell === target.shell &&
              rule.prefix.length === target.prefix.length &&
              rule.prefix.every((seg, idx) => seg === target.prefix[idx])
            ),
        );
      } else if (target.kind === "extra_dir") {
        nextEntry.extraDirs = nextEntry.extraDirs.filter(
          (dir) => dir.canonicalDir !== target.canonicalDir,
        );
      } else if (target.kind === "tool") {
        nextEntry.allowedTools = nextEntry.allowedTools.filter(
          (toolName) => toolName !== target.toolName,
        );
      }
      if (
        nextEntry.commandPrefixes.length === 0 &&
        nextEntry.extraDirs.length === 0 &&
        nextEntry.allowedTools.length === 0
      ) {
        Reflect.deleteProperty(nextTrust, input.workspaceKey);
      }
    }
  }
  ctx.policy = { ...ctx.policy, workspaceTrust: nextTrust };
  return Promise.resolve(cloneDto(ctx.policy));
}
