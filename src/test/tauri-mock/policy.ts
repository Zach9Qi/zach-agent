// 持久化安全策略防绕过校验（对齐 crates/agent-runtime/src/policy_config.rs:79-273）。

import type { IpcError } from "../../types/ipc-common";
import type {
  CustomPolicyRuleDto,
  SaveSecurityPolicyInput,
  SecurityPolicyDto,
} from "../../types/ipc-policy";
import { clonePolicy, hasControlChar, invalidInput } from "./defaults";
import type { MockRuntimeContext } from "./types";

const CONTROLLED_BUILTIN_TOOLS: ReadonlySet<string> = new Set([
  "read",
  "write",
  "edit",
  "grep",
  "find",
  "exec",
  "terminals",
]);

const VALID_RISK_LEVELS: ReadonlySet<string> = new Set(["low", "medium", "high"]);
const MAX_RULE_ID_BYTES = 64;
const MAX_RULE_REASON_CHARS = 200;

function validateRuleId(raw: string): { ok: true; value: string } | { ok: false; error: IpcError } {
  if (!raw || raw.length > MAX_RULE_ID_BYTES) {
    return {
      ok: false,
      error: invalidInput(`策略规则 ID 长度须在 1 到 ${MAX_RULE_ID_BYTES} 字节之间`),
    };
  }
  if (!/^[A-Za-z0-9_:-]+$/.test(raw)) {
    return {
      ok: false,
      error: invalidInput("策略规则 ID 仅允许使用 ASCII 字母、数字、下划线、冒号与连字符"),
    };
  }
  const lower = raw.toLowerCase();
  if (lower.startsWith("default-") || lower.startsWith("baseline-")) {
    return {
      ok: false,
      error: invalidInput("策略规则 ID 不能使用宿主保留前缀 `default-` 或 `baseline-`"),
    };
  }
  return { ok: true, value: raw };
}

function validateRuleReason(
  raw: string,
): { ok: true; value: string } | { ok: false; error: IpcError } {
  if (raw.includes("\0") || hasControlChar(raw)) {
    return { ok: false, error: invalidInput("策略规则说明不能包含控制字符") };
  }
  const trimmed = raw.trim();
  if (!trimmed) {
    return { ok: false, error: invalidInput("策略规则说明不能为空") };
  }
  if (Array.from(trimmed).length > MAX_RULE_REASON_CHARS) {
    return {
      ok: false,
      error: invalidInput(`策略规则说明不能超过 ${MAX_RULE_REASON_CHARS} 个字符`),
    };
  }
  return { ok: true, value: trimmed };
}

function validateOptionalToolName(
  raw: string | null | undefined,
): { ok: true; value: string | undefined } | { ok: false; error: IpcError } {
  if (raw === undefined || raw === null) return { ok: true, value: undefined };
  if (raw.includes("\0") || hasControlChar(raw)) {
    return { ok: false, error: invalidInput("规则 toolName 不能包含控制字符") };
  }
  const trimmed = raw.trim();
  if (!trimmed) {
    return { ok: false, error: invalidInput("规则 toolName 不能为空白") };
  }
  if (/\s/.test(trimmed)) {
    return { ok: false, error: invalidInput("规则 toolName 不能包含空白字符") };
  }
  return { ok: true, value: trimmed };
}

function validateOptionalPattern(
  fieldName: string,
  raw: string | null | undefined,
): { ok: true; value: string | undefined } | { ok: false; error: IpcError } {
  if (raw === undefined || raw === null) return { ok: true, value: undefined };
  if (raw.includes("\0") || hasControlChar(raw)) {
    return { ok: false, error: invalidInput(`规则 ${fieldName} 不能包含控制字符或空字节`) };
  }
  const trimmed = raw.trim();
  if (!trimmed) {
    return { ok: false, error: invalidInput(`规则 ${fieldName} 不能为空白`) };
  }
  if (/[^\S ]/.test(trimmed)) {
    return { ok: false, error: invalidInput(`规则 ${fieldName} 仅允许包含普通空格字符`) };
  }
  return { ok: true, value: trimmed };
}

export function validateCustomPolicyRule(
  rule: CustomPolicyRuleDto,
): { ok: true; value: CustomPolicyRuleDto } | { ok: false; error: IpcError } {
  const idRes = validateRuleId(rule.id);
  if (!idRes.ok) return idRes;
  const reasonRes = validateRuleReason(rule.reason);
  if (!reasonRes.ok) return reasonRes;

  const riskLevel = rule.riskLevel;
  const hasRiskLevel = riskLevel !== undefined && riskLevel !== null;
  if (rule.effect === "ask") {
    if (!hasRiskLevel || !VALID_RISK_LEVELS.has(riskLevel)) {
      return {
        ok: false,
        error: invalidInput("Ask 策略规则必须指定 riskLevel（low / medium / high）"),
      };
    }
  } else if (hasRiskLevel) {
    return {
      ok: false,
      error: invalidInput("Allow 与 Deny 策略规则不能传入 riskLevel"),
    };
  }

  const toolRes = validateOptionalToolName(rule.toolName);
  if (!toolRes.ok) return toolRes;
  const pathRes = validateOptionalPattern("pathPattern", rule.pathPattern);
  if (!pathRes.ok) return pathRes;
  const cmdRes = validateOptionalPattern("commandPattern", rule.commandPattern);
  if (!cmdRes.ok) return cmdRes;

  if (toolRes.value === undefined && pathRes.value === undefined && cmdRes.value === undefined) {
    return {
      ok: false,
      error: invalidInput("自定义规则至少须填写 toolName、pathPattern 或 commandPattern 中的一项"),
    };
  }

  if (cmdRes.value !== undefined && toolRes.value !== "exec") {
    return {
      ok: false,
      error: invalidInput("包含 commandPattern 的规则必须将 toolName 精确指定为 exec"),
    };
  }

  if (rule.effect === "allow") {
    if (toolRes.value === undefined) {
      return {
        ok: false,
        error: invalidInput("Allow 规则必须精确指定单个受控内置工具名，禁止省略或通配"),
      };
    }
    if (!CONTROLLED_BUILTIN_TOOLS.has(toolRes.value)) {
      return {
        ok: false,
        error: invalidInput(
          `Allow 规则仅允许指定受控内置工具之一（${[...CONTROLLED_BUILTIN_TOOLS].join(", ")}），收到 \`${toolRes.value}\``,
        ),
      };
    }
    if (rule.workspaceBoundary === "outside_workspace") {
      return {
        ok: false,
        error: invalidInput("Allow 规则禁止将 workspaceBoundary 设为 outside_workspace"),
      };
    }
  }

  return {
    ok: true,
    value: {
      id: idRes.value,
      effect: rule.effect,
      ...(rule.riskLevel !== undefined ? { riskLevel: rule.riskLevel } : {}),
      ...(toolRes.value !== undefined ? { toolName: toolRes.value } : {}),
      workspaceBoundary: rule.workspaceBoundary,
      ...(pathRes.value !== undefined ? { pathPattern: pathRes.value } : {}),
      ...(cmdRes.value !== undefined ? { commandPattern: cmdRes.value } : {}),
      reason: reasonRes.value,
    },
  };
}

function validateDeniedPathPatterns(
  raw: readonly string[],
): { ok: true; value: string[] } | { ok: false; error: IpcError } {
  const out: string[] = [];
  const seen = new Set<string>();
  for (const item of raw) {
    if (item.includes("\0") || hasControlChar(item)) {
      return { ok: false, error: invalidInput("禁用路径模式不能包含控制字符或空字节") };
    }
    const trimmed = item.trim();
    if (!trimmed) {
      return { ok: false, error: invalidInput("禁用路径模式不能为空白") };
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
  if ("enableHighRiskCommandBaseline" in raw) {
    return Promise.reject(invalidInput("不允许通过 IPC 修改高危命令拒绝基线"));
  }

  const validatedRules: CustomPolicyRuleDto[] = [];
  const seenIds = new Set<string>();
  for (const rule of raw.customRules) {
    const res = validateCustomPolicyRule(rule);
    if (!res.ok) return Promise.reject(res.error);
    if (seenIds.has(res.value.id)) {
      return Promise.reject(invalidInput(`策略规则 ID \`${res.value.id}\` 重复`));
    }
    seenIds.add(res.value.id);
    validatedRules.push(res.value);
  }

  const deniedRes = validateDeniedPathPatterns(raw.deniedPathPatterns);
  if (!deniedRes.ok) return Promise.reject(deniedRes.error);

  ctx.policy = {
    ...ctx.policy,
    builtinDefaults: { ...raw.builtinDefaults },
    customRules: validatedRules,
    deniedPathPatterns: deniedRes.value,
    enableHighRiskCommandBaseline: true,
  };
  return Promise.resolve(clonePolicy(ctx.policy));
}
