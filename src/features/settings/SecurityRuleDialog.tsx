import { useState, type FormEvent } from "react";

import { Button } from "@/lib/ui/button";
import { Dialog } from "@/lib/ui/dialog";
import { Select } from "@/lib/ui/select";
import { SettingsGroup, SettingsRow } from "@/lib/ui/settings-group";
import type { CustomPolicyRuleDto } from "@/types/ipc-policy";

import {
  applyRuleEffectChange,
  applyRuleToolChange,
  getRuleBoundaryOptions,
  getRuleToolOptions,
  POLICY_EFFECT_OPTIONS,
  RISK_LEVEL_OPTIONS,
  RULE_FIELD_CLASS,
  validateAndBuildCustomRule,
  type RuleDraft,
} from "./security-policy-draft";

export interface SecurityRuleDialogProps {
  initialDraft: RuleDraft;
  saving: boolean;
  onClose: () => void;
  onApply: (rule: CustomPolicyRuleDto) => void;
}

export function SecurityRuleDialog({
  initialDraft,
  saving,
  onClose,
  onApply,
}: SecurityRuleDialogProps) {
  const [draft, setDraft] = useState<RuleDraft>(initialDraft);
  const [ruleError, setRuleError] = useState<string | null>(null);

  function handleClose() {
    if (saving) return;
    onClose();
  }

  function handleSubmit(event: FormEvent<HTMLFormElement>) {
    event.preventDefault();
    const validation = validateAndBuildCustomRule(draft);
    if (!validation.ok) {
      setRuleError(validation.message);
      return;
    }
    onApply(validation.rule);
  }

  const ruleToolOptions = getRuleToolOptions(draft.effect);
  const ruleBoundaryOptions = getRuleBoundaryOptions(draft.effect);

  return (
    <Dialog
      open
      size="md"
      title={draft.editingIndex === null ? "新增自定义规则" : `编辑规则：${draft.id}`}
      description="规则会先加入当前待保存列表，关闭后点击页面底部的「保存安全策略」统一生效"
      closeDisabled={saving}
      onClose={handleClose}
      onSubmit={handleSubmit}
      footer={
        <div className="space-y-2.5">
          {ruleError && (
            <div role="alert" className="rounded-sm bg-danger-soft px-3 py-2 text-ui text-danger">
              {ruleError}
            </div>
          )}
          <div className="flex items-center justify-end gap-2">
            <Button variant="outline" className="h-8 px-3" disabled={saving} onClick={handleClose}>
              取消
            </Button>
            <Button type="submit" variant="ink" className="h-8 px-4" disabled={saving}>
              应用规则
            </Button>
          </div>
        </div>
      }
    >
      <SettingsGroup title="规则参数">
        <SettingsRow
          label="规则 ID"
          description="仅允许 ASCII 字母、数字、下划线、冒号与连字符，禁 default-/baseline- 前缀"
          control={(ids) => (
            <input
              {...ids}
              type="text"
              value={draft.id}
              disabled={saving}
              onChange={(event) => {
                const value = event.target.value;
                setDraft((prev) => ({ ...prev, id: value }));
                setRuleError(null);
              }}
              placeholder="例如：rule-git-status"
              className={RULE_FIELD_CLASS}
            />
          )}
        />

        <SettingsRow
          label="策略动作"
          description="优先级：拒绝 > 询问 > 允许"
          control={(ids) => (
            <Select
              {...ids}
              value={draft.effect}
              options={POLICY_EFFECT_OPTIONS}
              disabled={saving}
              onValueChange={(nextEffect) => {
                setDraft((prev) => applyRuleEffectChange(prev, nextEffect));
                setRuleError(null);
              }}
            />
          )}
        />

        {draft.effect === "ask" && (
          <SettingsRow
            label="风险级别"
            description="高风险审批卡在流内不显示“始终允许”按钮"
            control={(ids) => (
              <Select
                {...ids}
                value={draft.riskLevel}
                options={RISK_LEVEL_OPTIONS}
                disabled={saving}
                onValueChange={(value) => {
                  setDraft((prev) => ({ ...prev, riskLevel: value }));
                }}
              />
            )}
          />
        )}

        <SettingsRow
          label="目标工具"
          description={
            draft.effect === "allow"
              ? "允许规则必须精确指定单个受控内置工具"
              : "留空表示匹配全部受控工具（支持按路径跨工具拦截）"
          }
          control={(ids) => (
            <Select
              {...ids}
              value={draft.toolName}
              options={ruleToolOptions}
              disabled={saving}
              onValueChange={(nextTool) => {
                setDraft((prev) => applyRuleToolChange(prev, nextTool));
                setRuleError(null);
              }}
            />
          )}
        />

        <SettingsRow
          label="工作区边界"
          description="限定规则仅在工作区内、工作区外或任意位置生效"
          control={(ids) => (
            <Select
              {...ids}
              value={draft.workspaceBoundary}
              options={ruleBoundaryOptions}
              disabled={saving}
              onValueChange={(value) => {
                setDraft((prev) => ({ ...prev, workspaceBoundary: value }));
              }}
            />
          )}
        />

        <SettingsRow
          label="路径模式（可选）"
          description="支持通配符与空格（如 My Docs/**、**/*.secret）"
          control={(ids) => (
            <input
              {...ids}
              type="text"
              value={draft.pathPattern}
              disabled={saving}
              onChange={(event) => {
                const value = event.target.value;
                setDraft((prev) => ({ ...prev, pathPattern: value }));
                setRuleError(null);
              }}
              placeholder="例如：docs/**"
              className={RULE_FIELD_CLASS}
            />
          )}
        />

        {draft.toolName === "terminal_exec" && (
          <SettingsRow
            label="命令模式（可选）"
            description="仅限 terminal_exec，支持空格与通配（如 git status*）"
            control={(ids) => (
              <input
                {...ids}
                type="text"
                value={draft.commandPattern}
                disabled={saving}
                onChange={(event) => {
                  const value = event.target.value;
                  setDraft((prev) => ({ ...prev, commandPattern: value }));
                  setRuleError(null);
                }}
                placeholder="例如：git status*"
                className={RULE_FIELD_CLASS}
              />
            )}
          />
        )}

        <SettingsRow
          label="规则说明"
          description="触发审批或拒绝时展示给用户的具体原因"
          control={(ids) => (
            <input
              {...ids}
              type="text"
              value={draft.reason}
              disabled={saving}
              onChange={(event) => {
                const value = event.target.value;
                setDraft((prev) => ({ ...prev, reason: value }));
                setRuleError(null);
              }}
              placeholder="例如：修改文档前需人工确认"
              className={RULE_FIELD_CLASS}
            />
          )}
        />
      </SettingsGroup>
    </Dialog>
  );
}
