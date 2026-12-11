// @vitest-environment node
import { describe, expect, it } from "vitest";

import type { CustomPolicyRuleDto } from "@/types/ipc-policy";

import {
  applyRuleEffectChange,
  applyRuleToolChange,
  createDraftFromRule,
  createNewRuleDraft,
  DEFAULT_BUILTIN_DEFAULTS,
  generateRuleId,
  getRuleBoundaryOptions,
  getRuleToolOptions,
  validateAndBuildCustomRule,
} from "./security-policy-draft";

describe("security-policy-draft 纯函数", () => {
  it("DEFAULT_BUILTIN_DEFAULTS 默认放行文件与 Agent 终端工具，terminalReadUser 默认 ask", () => {
    expect(DEFAULT_BUILTIN_DEFAULTS).toEqual({
      fileRead: "allow",
      fileList: "allow",
      fileWrite: "allow",
      fileEdit: "allow",
      terminalExec: "allow",
      terminalList: "allow",
      terminalRead: "allow",
      terminalReadUser: "ask",
      terminalInterrupt: "allow",
    });
  });
  it("generateRuleId 避开既有规则编号", () => {
    const existing: CustomPolicyRuleDto[] = [
      {
        id: "custom-rule-1",
        effect: "deny",
        workspaceBoundary: "any",
        pathPattern: "**/*.env",
        reason: "禁止访问敏感文件",
      },
    ];
    expect(generateRuleId(existing)).toBe("custom-rule-2");
  });

  it("applyRuleEffectChange 切为 allow 时强制收窄工具、工作区边界与命令模式", () => {
    const draft = {
      ...createNewRuleDraft([]),
      effect: "deny" as const,
      toolName: "",
      workspaceBoundary: "outside_workspace" as const,
      commandPattern: "rm -rf*",
    };
    const next = applyRuleEffectChange(draft, "allow");
    expect(next.toolName).toBe("file_read");
    expect(next.workspaceBoundary).toBe("inside_workspace");
    expect(next.commandPattern).toBe("");
  });

  it("applyRuleToolChange 切离 terminal_exec 时清空 commandPattern", () => {
    const draft = {
      ...createNewRuleDraft([]),
      toolName: "terminal_exec",
      commandPattern: "git status*",
    };
    expect(applyRuleToolChange(draft, "file_read").commandPattern).toBe("");
    expect(applyRuleToolChange(draft, "terminal_exec").commandPattern).toBe("git status*");
  });

  it("validateAndBuildCustomRule 拦截缺失字段、非终端命令模式与无目标 allow 规则", () => {
    const base = createNewRuleDraft([]);
    expect(validateAndBuildCustomRule({ ...base, id: "  ", reason: "ok", toolName: "file_read" })).toEqual({
      ok: false,
      message: "规则 ID 不能为空",
    });
    expect(validateAndBuildCustomRule({ ...base, reason: "  ", toolName: "file_read" })).toEqual({
      ok: false,
      message: "规则说明不能为空",
    });
    expect(validateAndBuildCustomRule({ ...base, reason: "缺少匹配条件" })).toEqual({
      ok: false,
      message: "目标工具、路径模式与命令模式至少填写一项",
    });
    expect(
      validateAndBuildCustomRule({
        ...base,
        toolName: "file_read",
        commandPattern: "git status*",
        reason: "误填命令模式",
      }),
    ).toEqual({
      ok: false,
      message: "填写命令模式时目标工具必须选择终端命令",
    });
    expect(
      validateAndBuildCustomRule({
        ...base,
        effect: "allow",
        toolName: "",
        pathPattern: "docs/**",
        reason: "允许规则未指定工具",
      }),
    ).toEqual({
      ok: false,
      message: "允许规则必须指定具体工具",
    });

    const okAsk = validateAndBuildCustomRule({
      ...base,
      effect: "ask",
      riskLevel: "high",
      pathPattern: "prod/**",
      reason: "生产目录需高风险确认",
    });
    expect(okAsk).toEqual({
      ok: true,
      rule: {
        id: "custom-rule-1",
        effect: "ask",
        riskLevel: "high",
        workspaceBoundary: "inside_workspace",
        pathPattern: "prod/**",
        reason: "生产目录需高风险确认",
      },
    });

    const okAllow = validateAndBuildCustomRule({
      ...base,
      effect: "allow",
      toolName: "terminal_exec",
      commandPattern: "git status*",
      reason: "放行只读状态查询",
    });
    expect(okAllow.ok).toBe(true);
    if (okAllow.ok) {
      expect(okAllow.rule.riskLevel).toBeUndefined();
    }
  });

  it("选项派生与编辑草稿回填一致", () => {
    expect(getRuleToolOptions("allow").some((o) => o.value === "")).toBe(false);
    expect(getRuleToolOptions("deny").some((o) => o.value === "")).toBe(true);
    expect(getRuleBoundaryOptions("allow").some((o) => o.value === "outside_workspace")).toBe(
      false,
    );
    expect(getRuleBoundaryOptions("ask").some((o) => o.value === "outside_workspace")).toBe(true);

    const rule: CustomPolicyRuleDto = {
      id: "rule-docs",
      effect: "ask",
      riskLevel: "medium",
      toolName: "file_edit",
      workspaceBoundary: "inside_workspace",
      pathPattern: "docs/**",
      reason: "修改文档前确认",
    };
    expect(createDraftFromRule(rule, 2)).toMatchObject({
      editingIndex: 2,
      id: "rule-docs",
      toolName: "file_edit",
      pathPattern: "docs/**",
    });
  });
});
