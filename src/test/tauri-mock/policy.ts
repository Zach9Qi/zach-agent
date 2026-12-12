// 持久化安全策略防绕过校验与工作区信任撤销（对齐 ADR-0028）。

import type { ApprovalMode, IpcError } from "../../types/ipc-common";
import type {
  RevokeWorkspaceTrustInput,
  SaveSecurityPolicyInput,
  SecurityPolicyDto,
} from "../../types/ipc-policy";
import { clonePolicy, cloneWorkspaceTrust, hasControlChar, invalidInput } from "./defaults";
import type { MockRuntimeContext } from "./types";

const VALID_APPROVAL_MODES: ReadonlySet<string> = new Set<ApprovalMode>([
  "read_only",
  "auto_edit",
  "full_auto",
]);

function validateProtectedPaths(
  raw: readonly string[],
): { ok: true; value: string[] } | { ok: false; error: IpcError } {
  const out: string[] = [];
  const seen = new Set<string>();
  for (const item of raw) {
    if (item.includes("\0") || hasControlChar(item)) {
      return { ok: false, error: invalidInput("受保护路径模式不能包含控制字符或空字节") };
    }
    const trimmed = item.trim();
    if (!trimmed) {
      return { ok: false, error: invalidInput("受保护路径模式不能为空白") };
    }
    if (!seen.has(trimmed)) {
      seen.add(trimmed);
      out.push(trimmed);
    }
  }
  return { ok: true, value: out };
}

export function handleSaveSecurityPolicy(
  ctx: MockRuntimeContext,
  raw: (SaveSecurityPolicyInput & Record<string, unknown>) | undefined,
): Promise<SecurityPolicyDto> {
  if (!raw) return Promise.reject(invalidInput("缺少 input 参数"));
  if (
    "workspaceTrust" in raw ||
    "enableHighRiskCommandBaseline" in raw ||
    "builtinDefaults" in raw ||
    "customRules" in raw
  ) {
    return Promise.reject(invalidInput("不允许通过 save_security_policy 提交该字段"));
  }
  if (!VALID_APPROVAL_MODES.has(raw.defaultMode)) {
    return Promise.reject(invalidInput("无效的 defaultMode 审批模式"));
  }

  const protectedRes = validateProtectedPaths(raw.protectedPaths);
  if (!protectedRes.ok) return Promise.reject(protectedRes.error);

  ctx.policy = {
    ...ctx.policy,
    defaultMode: raw.defaultMode,
    protectedPaths: protectedRes.value,
  };
  return Promise.resolve(clonePolicy(ctx.policy));
}

export function handleRevokeWorkspaceTrust(
  ctx: MockRuntimeContext,
  input: RevokeWorkspaceTrustInput | undefined,
): Promise<SecurityPolicyDto> {
  if (!input || !input.workspaceKey.trim()) {
    return Promise.reject(invalidInput("workspaceKey 不能为空"));
  }
  const entry = ctx.policy.workspaceTrust[input.workspaceKey];
  if (!entry) {
    return Promise.resolve(clonePolicy(ctx.policy));
  }

  let nextTrust = cloneWorkspaceTrust(ctx.policy.workspaceTrust);
  const target = input.target;
  if (target.kind === "all") {
    nextTrust = Object.fromEntries(
      Object.entries(nextTrust).filter(([key]) => key !== input.workspaceKey),
    );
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
        nextTrust = Object.fromEntries(
          Object.entries(nextTrust).filter(([key]) => key !== input.workspaceKey),
        );
      }
    }
  }
  ctx.policy = { ...ctx.policy, workspaceTrust: nextTrust };
  return Promise.resolve(clonePolicy(ctx.policy));
}
