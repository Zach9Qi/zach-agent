import { useState, type FormEvent } from "react";

import { Button } from "@/lib/ui/button";
import { Dialog } from "@/lib/ui/dialog";
import { SegmentedControl } from "@/lib/ui/segmented-control";
import { Select } from "@/lib/ui/select";
import { SettingsGroup, SettingsRow } from "@/lib/ui/settings-group";
import { normalizeIpcError } from "@/services/chat";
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
  onApply: (rule: CustomPolicyRuleDto) => Promise<void>;
}

export function SecurityRuleDialog({
  initialDraft,
  saving,
  onClose,
  onApply,
}: SecurityRuleDialogProps) {
  const [draft, setDraft] = useState<RuleDraft>(initialDraft);
  const [submitting, setSubmitting] = useState(false);
  const [ruleError, setRuleError] = useState<string | null>(null);

  const busy = saving || submitting;

  function handleClose() {
    if (busy) return;
    onClose();
  }

  async function handleSubmit(event: FormEvent<HTMLFormElement>) {
    event.preventDefault();
    if (busy) return;
    const validation = validateAndBuildCustomRule(draft);
    if (!validation.ok) {
      setRuleError(validation.message);
      return;
    }
    setSubmitting(true);
    setRuleError(null);
    try {
      await onApply(validation.rule);
    } catch (error) {
      setRuleError(normalizeIpcError(error).message);
    } finally {
      setSubmitting(false);
    }
  }

  const ruleToolOptions = getRuleToolOptions(draft.effect);
  const ruleBoundaryOptions = getRuleBoundaryOptions(draft.effect);

  return (
    <Dialog
      open
      size="md"
      title={draft.editingIndex === null ? "添加自定义规则" : `编辑规则：${draft.id}`}
      closeDisabled={busy}
      onClose={handleClose}
      onSubmit={(event) => void handleSubmit(event)}
      footer={
        <div className="space-y-2.5">
          {ruleError && (
            <div role="alert" className="rounded-sm bg-danger-soft px-3 py-2 text-ui text-danger">
              {ruleError}
            </div>
          )}
          <div className="flex items-center justify-end gap-2">
            <Button variant="outline" className="h-8 px-3" disabled={busy} onClick={handleClose}>
              取消
            </Button>
            <Button type="submit" variant="ink" className="h-8 px-4" disabled={busy}>
              {busy ? "保存中..." : "保存规则"}
            </Button>
          </div>
        </div>
      }
    >
      <SettingsGroup title="规则设置">
        <SettingsRow
          label="规则名称"
          control={(ids) => (
            <input
              {...ids}
              type="text"
              value={draft.id}
              disabled={busy}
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
          kind="action"
          label="策略动作"
          control={() => (
            <SegmentedControl
              aria-label="策略动作"
              size="sm"
              value={draft.effect}
              options={POLICY_EFFECT_OPTIONS}
              disabled={busy}
              onValueChange={(nextEffect) => {
                setDraft((prev) => applyRuleEffectChange(prev, nextEffect));
                setRuleError(null);
              }}
            />
          )}
        />

        {draft.effect === "ask" && (
          <SettingsRow
            kind="action"
            label="风险级别"
            control={() => (
              <SegmentedControl
                aria-label="风险级别"
                size="sm"
                value={draft.riskLevel}
                options={RISK_LEVEL_OPTIONS}
                disabled={busy}
                onValueChange={(value) => {
                  setDraft((prev) => ({ ...prev, riskLevel: value }));
                }}
              />
            )}
          />
        )}

        <SettingsRow
          label="目标工具"
          control={(ids) => (
            <Select
              {...ids}
              value={draft.toolName}
              options={ruleToolOptions}
              disabled={busy}
              onValueChange={(nextTool) => {
                setDraft((prev) => applyRuleToolChange(prev, nextTool));
                setRuleError(null);
              }}
            />
          )}
        />

        <SettingsRow
          kind="action"
          label="作用范围"
          control={() => (
            <SegmentedControl
              aria-label="作用范围"
              size="sm"
              value={draft.workspaceBoundary}
              options={ruleBoundaryOptions}
              disabled={busy}
              onValueChange={(value) => {
                setDraft((prev) => ({ ...prev, workspaceBoundary: value }));
              }}
            />
          )}
        />

        <SettingsRow
          label="路径模式"
          control={(ids) => (
            <input
              {...ids}
              type="text"
              value={draft.pathPattern}
              disabled={busy}
              onChange={(event) => {
                const value = event.target.value;
                setDraft((prev) => ({ ...prev, pathPattern: value }));
                setRuleError(null);
              }}
              placeholder="可选，如 docs/**"
              className={RULE_FIELD_CLASS}
            />
          )}
        />

        {draft.toolName === "terminal_exec" && (
          <SettingsRow
            label="命令模式"
            control={(ids) => (
              <input
                {...ids}
                type="text"
                value={draft.commandPattern}
                disabled={busy}
                onChange={(event) => {
                  const value = event.target.value;
                  setDraft((prev) => ({ ...prev, commandPattern: value }));
                  setRuleError(null);
                }}
                placeholder="可选，如 git status*"
                className={RULE_FIELD_CLASS}
              />
            )}
          />
        )}

        <SettingsRow
          label="原因说明"
          control={(ids) => (
            <input
              {...ids}
              type="text"
              value={draft.reason}
              disabled={busy}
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
