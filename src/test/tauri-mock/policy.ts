// 安全策略、工作区内容信任与持久信任撤销的薄命令 stub。

import type {
  RevokeWorkspaceTrustInput,
  SaveSecurityPolicyInput,
  SecurityPolicyDto,
  SetWorkspaceContentTrustInput,
} from "../../types/ipc-policy";
import { cloneDto, invalidInput } from "./defaults";
import type { MockRuntimeContext } from "./types";

export function handleSaveSecurityPolicy(
  ctx: MockRuntimeContext,
  raw: (SaveSecurityPolicyInput & Record<string, unknown>) | undefined,
): Promise<SecurityPolicyDto> {
  if (!raw) return Promise.reject(invalidInput("缺少 input 参数"));
  ctx.policy = { ...ctx.policy, defaultMode: raw.defaultMode, protectedPaths: [...raw.protectedPaths] };
  return Promise.resolve(cloneDto(ctx.policy));
}

export function handleSetWorkspaceContentTrust(
  ctx: MockRuntimeContext,
  input: SetWorkspaceContentTrustInput | undefined,
): Promise<SecurityPolicyDto> {
  const key = input?.workspaceRoot.trim() ?? "";
  if (!key || !input) return Promise.reject(invalidInput("workspaceRoot 不能为空"));
  const nextTrust = cloneDto(ctx.policy.workspaceTrust);
  const existing = nextTrust[key] ?? { commandPrefixes: [], extraDirs: [], allowedTools: [] };
  nextTrust[key] = { ...existing, contentTrust: input.decision };
  ctx.policy = { ...ctx.policy, workspaceTrust: nextTrust };
  return Promise.resolve(cloneDto(ctx.policy));
}

export function handleRevokeWorkspaceTrust(
  ctx: MockRuntimeContext,
  input: RevokeWorkspaceTrustInput | undefined,
): Promise<SecurityPolicyDto> {
  if (!input?.workspaceKey.trim()) return Promise.reject(invalidInput("workspaceKey 不能为空"));
  if (!ctx.policy.workspaceTrust[input.workspaceKey]) return Promise.resolve(cloneDto(ctx.policy));

  const nextTrust = cloneDto(ctx.policy.workspaceTrust);
  const target = input.target;
  if (target.kind === "all") {
    Reflect.deleteProperty(nextTrust, input.workspaceKey);
  } else {
    const nextEntry = nextTrust[input.workspaceKey];
    if (nextEntry) {
      if (target.kind === "command_prefix") {
        nextEntry.commandPrefixes = nextEntry.commandPrefixes.filter(
          (r) =>
            !(
              r.shell === target.shell &&
              r.prefix.length === target.prefix.length &&
              r.prefix.every((seg, idx) => seg === target.prefix[idx])
            ),
        );
      } else if (target.kind === "extra_dir") {
        nextEntry.extraDirs = nextEntry.extraDirs.filter((d) => d.canonicalDir !== target.canonicalDir);
      } else if (target.kind === "tool") {
        nextEntry.allowedTools = nextEntry.allowedTools.filter((name) => name !== target.toolName);
      } else if (target.kind === "content_trust") {
        Reflect.deleteProperty(nextEntry, "contentTrust");
      }
      if (
        nextEntry.commandPrefixes.length === 0 &&
        nextEntry.extraDirs.length === 0 &&
        nextEntry.allowedTools.length === 0 &&
        nextEntry.contentTrust === undefined
      ) {
        Reflect.deleteProperty(nextTrust, input.workspaceKey);
      }
    }
  }
  ctx.policy = { ...ctx.policy, workspaceTrust: nextTrust };
  return Promise.resolve(cloneDto(ctx.policy));
}
