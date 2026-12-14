import X from "~icons/lucide/x";
import { useId } from "react";

import { cn } from "@/lib/cn";
import { TextField } from "@/lib/ui/text-field";
import type { SkillSummaryDto } from "@/types/ipc-prompts";

import type {
  SlashCommandAvailability,
  SlashCommandDefinition,
} from "./slash-command-registry";
import { hasMissingRequiredTemplateArgs, type ComposerDraft } from "./slash-commands";

export interface ComposerCommandBarProps {
  draft: ComposerDraft;
  activeCommand: SlashCommandDefinition | null;
  activeCommandAvailability: SlashCommandAvailability | null;
  skills: readonly SkillSummaryDto[];
  onExit: () => void;
  onTemplateArgChange: (name: string, value: string) => void;
  onSubmit: () => void;
}

interface ChipSummary {
  readonly chipKey: string;
  readonly chipLabel: string;
  readonly mono: boolean;
  readonly description: string;
  readonly hint?: string;
}

function resolveChipSummary(
  draft: ComposerDraft,
  activeCommand: SlashCommandDefinition | null,
  activeCommandAvailability: SlashCommandAvailability | null,
  skills: readonly SkillSummaryDto[],
): ChipSummary | null {
  if (activeCommand !== null) {
    const disabledReason =
      activeCommandAvailability && !activeCommandAvailability.enabled
        ? activeCommandAvailability.disabledReason
        : undefined;
    return {
      chipKey: activeCommand.id,
      chipLabel: activeCommand.command,
      mono: true,
      description: activeCommand.description,
      ...(disabledReason ? { hint: disabledReason } : {}),
    };
  }

  if (draft.template) {
    const missingRequired = hasMissingRequiredTemplateArgs(
      draft.template,
      draft.templateArgs,
    );
    const description = draft.template.description
      ? `/${draft.template.id} · ${draft.template.description}`
      : `/${draft.template.id}`;
    return {
      chipKey: `template:${draft.template.id}`,
      chipLabel: draft.template.title,
      mono: false,
      description,
      ...(missingRequired ? { hint: "请填写必填参数" } : {}),
    };
  }

  if (draft.explicitSkills && draft.explicitSkills.length > 0) {
    const firstId = draft.explicitSkills[0] ?? "";
    const matched = skills.find((item) => item.id === firstId);
    const description = matched
      ? matched.displayName !== matched.id
        ? [matched.displayName, matched.description].filter(Boolean).join(" · ")
        : matched.description || "显式调用技能"
      : "显式调用技能";
    return {
      chipKey: `skill:${firstId}`,
      chipLabel: draft.explicitSkills.map((id) => `/skill:${id}`).join(" "),
      mono: true,
      description,
      ...(matched?.invocation === "manual_only" ? { hint: "仅手动" } : {}),
    };
  }

  return null;
}

/**
 * 输入舱顶部命令胶囊与快捷模板行内参数栏（T-121 / T-160）：
 * 统一承载系统命令（`/compact`）、快捷模板（含可选 `args` 行内参数输入）与 `/skill:<name>` 显式技能胶囊。
 */
export function ComposerCommandBar({
  draft,
  activeCommand,
  activeCommandAvailability,
  skills,
  onExit,
  onTemplateArgChange,
  onSubmit,
}: ComposerCommandBarProps) {
  const baseId = useId();
  const summary = resolveChipSummary(draft, activeCommand, activeCommandAvailability, skills);
  if (!summary) return null;

  const templateArgs = activeCommand === null && draft.template ? draft.template.args : [];

  return (
    <div
      data-composer-command-bar
      className="mb-2 space-y-2 border-b border-hairline pb-2"
    >
      <div className="flex min-w-0 items-center gap-2">
        <span
          data-composer-command-chip={summary.chipKey}
          className={cn(
            "inline-flex shrink-0 items-center gap-1 rounded-xs border border-accent-border bg-accent-tint px-1.5 py-0.5 text-meta font-medium text-accent",
            summary.mono && "font-mono",
          )}
        >
          <span>{summary.chipLabel}</span>
          <button
            type="button"
            aria-label="退出命令"
            title="退出命令（Backspace / Esc）"
            onClick={onExit}
            className="inline-flex size-4 items-center justify-center rounded-xs text-accent transition-colors duration-140 ease-apple hover:bg-fill-hover focus-visible:ring-2 focus-visible:ring-accent focus-visible:outline-none"
          >
            <X size={11} strokeWidth={1.8} aria-hidden />
          </button>
        </span>
        <span className="min-w-0 flex-1 truncate text-meta text-fg-secondary">
          {summary.description}
        </span>
        {summary.hint && (
          <span className="shrink-0 text-meta text-fg-secondary">{summary.hint}</span>
        )}
      </div>

      {templateArgs.length > 0 && (
        <div
          role="group"
          aria-label="模板参数"
          className="flex flex-wrap items-center gap-x-3 gap-y-1.5"
        >
          {templateArgs.map((arg) => {
            const argLabel = arg.label || arg.name;
            const inputId = `${baseId}-arg-${arg.name}`;
            const currentValue =
              draft.templateArgs && Object.hasOwn(draft.templateArgs, arg.name)
                ? (draft.templateArgs[arg.name] ?? "")
                : (arg.defaultValue ?? "");
            return (
              <div key={arg.name} className="flex min-w-0 items-center gap-1.5">
                <label htmlFor={inputId} className="shrink-0 text-meta text-fg-secondary">
                  {argLabel}
                  {arg.required && (
                    <span aria-hidden className="ml-0.5 text-danger">
                      *
                    </span>
                  )}
                </label>
                <TextField
                  id={inputId}
                  width="field"
                  value={currentValue}
                  placeholder={arg.description || arg.defaultValue || `输入${argLabel}`}
                  aria-label={argLabel}
                  aria-required={arg.required || undefined}
                  onChange={(event) => onTemplateArgChange(arg.name, event.target.value)}
                  onKeyDown={(event) => {
                    if (event.key === "Escape" && !event.nativeEvent.isComposing) {
                      event.preventDefault();
                      event.stopPropagation();
                      onExit();
                      return;
                    }
                    if (event.key === "Enter" && !event.nativeEvent.isComposing) {
                      event.preventDefault();
                      onSubmit();
                      return;
                    }
                    if (event.key === "Enter" && event.nativeEvent.isComposing) {
                      event.preventDefault();
                    }
                  }}
                />
              </div>
            );
          })}
        </div>
      )}
    </div>
  );
}
