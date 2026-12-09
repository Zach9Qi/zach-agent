import type { SelectOption } from "@/lib/ui/select";
import type {
  TerminalShellKind,
  TerminalShellPreference,
  TerminalShellsDto,
} from "@/types/ipc-terminal";

export const AUTO_TERMINAL_SHELL_VALUE = "auto" as const;

export type TerminalShellSelectValue = typeof AUTO_TERMINAL_SHELL_VALUE | TerminalShellPreference;

export interface TerminalShellNotice {
  kind: "fallback" | "unavailable";
  message: string;
}

const TERMINAL_SHELL_FALLBACK_LABELS: Readonly<Record<TerminalShellPreference, string>> = {
  pwsh: "PowerShell 7",
  windowsPowerShell: "Windows PowerShell 5.1",
  gitBash: "Git Bash",
  bash: "bash",
  zsh: "zsh",
};

function isTerminalShellPreference(id: TerminalShellKind): id is TerminalShellPreference {
  return id !== "sh";
}

export function toTerminalShellSelectValue(
  selected: TerminalShellPreference | null,
): TerminalShellSelectValue {
  return selected ?? AUTO_TERMINAL_SHELL_VALUE;
}

export function fromTerminalShellSelectValue(
  value: TerminalShellSelectValue,
): TerminalShellPreference | null {
  return value === AUTO_TERMINAL_SHELL_VALUE ? null : value;
}

function resolveSelectedShellLabel(
  selected: TerminalShellPreference,
  shells: TerminalShellsDto,
): string {
  return (
    shells.options.find((option) => option.id === selected)?.label ??
    TERMINAL_SHELL_FALLBACK_LABELS[selected]
  );
}

// 推导 Select 下拉选项：仅当实际生效项由自动解析得出（未显式选择，或已选项不可用而回退自动）时，
// 在“自动”项括号中展示 effective.label，避免显式选择 Git Bash/zsh 后把显式项误标为“自动”的解析目标。
export function buildTerminalShellSelectOptions(
  shells: TerminalShellsDto | null,
): SelectOption<TerminalShellSelectValue>[] {
  const autoLabel =
    shells !== null &&
    shells.effective !== null &&
    (shells.selected === null || shells.selectedUnavailable)
      ? `自动（${shells.effective.label}）`
      : "自动";
  const result: SelectOption<TerminalShellSelectValue>[] = [
    { value: AUTO_TERMINAL_SHELL_VALUE, label: autoLabel },
  ];
  if (!shells) return result;

  for (const option of shells.options) {
    if (!isTerminalShellPreference(option.id)) continue;
    if (option.available) {
      result.push({ value: option.id, label: option.label });
    } else {
      result.push({
        value: option.id,
        label: `${option.label}（未检测到）`,
        disabled: true,
      });
    }
  }

  // 跨平台迁移 settings.json 时，已存偏好可能不在当前平台候选表中；补一项禁用条目避免触发器显示空白。
  if (shells.selected !== null && !result.some((item) => item.value === shells.selected)) {
    result.push({
      value: shells.selected,
      label: `${TERMINAL_SHELL_FALLBACK_LABELS[shells.selected]}（未检测到）`,
      disabled: true,
    });
  }

  return result;
}

export function deriveTerminalShellNotice(
  shells: TerminalShellsDto | null,
): TerminalShellNotice | null {
  if (!shells) return null;

  if (shells.effective === null) {
    if (shells.selectedUnavailable && shells.selected !== null) {
      const selectedLabel = resolveSelectedShellLabel(shells.selected, shells);
      return {
        kind: "unavailable",
        message: `已选的 ${selectedLabel} 未检测到，且当前系统无可用 shell，终端工具当前不可用。`,
      };
    }
    return {
      kind: "unavailable",
      message: "当前系统未检测到可用的 shell，终端工具当前不可用。",
    };
  }

  if (shells.selectedUnavailable && shells.selected !== null) {
    const selectedLabel = resolveSelectedShellLabel(shells.selected, shells);
    return {
      kind: "fallback",
      message: `已选的 ${selectedLabel} 未检测到，当前使用 ${shells.effective.label}。`,
    };
  }

  return null;
}
