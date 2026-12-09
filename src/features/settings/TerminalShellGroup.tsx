import { Terminal, TriangleAlert } from "lucide-react";
import { useEffect, useMemo, useRef, useState } from "react";

import { Select } from "@/lib/ui/select";
import { SettingsGroup, SettingsRow } from "@/lib/ui/settings-group";
import { normalizeIpcError } from "@/services/chat";
import type { IpcError } from "@/types/ipc-common";
import type { TerminalShellPreference, TerminalShellsDto } from "@/types/ipc-terminal";

import {
  buildTerminalShellSelectOptions,
  deriveTerminalShellNotice,
  fromTerminalShellSelectValue,
  toTerminalShellSelectValue,
  type TerminalShellSelectValue,
} from "./terminal-shell-options";

export interface TerminalShellGroupProps {
  isDesktop: boolean;
  terminalShells: TerminalShellsDto | null;
  terminalShellsLoading: boolean;
  terminalShellsError: IpcError | null;
  onSetTerminalShell: (
    shell: TerminalShellPreference | null,
  ) => Promise<TerminalShellsDto | undefined>;
}

const SHELL_SWITCH_DESCRIPTION =
  "切换从下一轮对话生效；若实际生效的 shell 发生改变，所有会话已授予的“会话内始终允许”规则会立即清空，切回原 shell 也需重新授权。";

export function TerminalShellGroup({
  isDesktop,
  terminalShells,
  terminalShellsLoading,
  terminalShellsError,
  onSetTerminalShell,
}: TerminalShellGroupProps) {
  const [localOverride, setLocalOverride] = useState<{
    baseProp: TerminalShellsDto | null;
    resolved: TerminalShellsDto;
  } | null>(null);
  const [pendingValue, setPendingValue] = useState<TerminalShellSelectValue | null>(null);
  const [saveError, setSaveError] = useState<IpcError | null>(null);
  const mountedRef = useRef(true);

  useEffect(() => {
    mountedRef.current = true;
    return () => {
      mountedRef.current = false;
    };
  }, []);

  // 以上游 terminalShells 引用为作用域派生本地覆盖态：保存成功后即时反映返回 DTO，上游刷新时自动回落最新探测快照。
  const activeShells =
    localOverride && localOverride.baseProp === terminalShells
      ? localOverride.resolved
      : terminalShells;

  const ready = isDesktop && activeShells !== null;
  const saving = pendingValue !== null;
  const persistedValue = toTerminalShellSelectValue(activeShells?.selected ?? null);
  const displayValue = pendingValue ?? persistedValue;

  const options = useMemo(() => buildTerminalShellSelectOptions(activeShells), [activeShells]);
  const notice = useMemo(() => deriveTerminalShellNotice(activeShells), [activeShells]);

  async function handleValueChange(nextValue: TerminalShellSelectValue) {
    if (!ready || saving) return;
    const nextPref = fromTerminalShellSelectValue(nextValue);
    if (nextPref === (activeShells?.selected ?? null)) return;

    setSaveError(null);
    setPendingValue(nextValue);
    try {
      const updated = await onSetTerminalShell(nextPref);
      if (mountedRef.current && updated) {
        setLocalOverride({ baseProp: terminalShells, resolved: updated });
      }
    } catch (error) {
      if (mountedRef.current) {
        setSaveError(normalizeIpcError(error));
      }
    } finally {
      if (mountedRef.current) {
        setPendingValue(null);
      }
    }
  }

  const statusNote = !isDesktop
    ? "桌面应用中可用"
    : terminalShellsLoading && activeShells === null
      ? "正在读取配置"
      : null;

  const activeError = saveError
    ? saveError.message
    : isDesktop && terminalShellsError
      ? activeShells === null
        ? `无法读取受控终端 shell 配置：${terminalShellsError.message}`
        : `刷新受控终端 shell 配置失败：${terminalShellsError.message}`
      : null;

  return (
    <div className="space-y-2">
      <SettingsGroup title="终端">
        {statusNote && (
          <div className="px-4 py-3 text-ui text-fg-secondary" role="status">
            {statusNote}
          </div>
        )}
        <SettingsRow
          label="终端 shell"
          description={SHELL_SWITCH_DESCRIPTION}
          icon={<Terminal size={16} strokeWidth={1.6} aria-hidden />}
          control={(ids) => (
            <Select
              {...ids}
              value={displayValue}
              options={options}
              disabled={!ready || saving}
              onValueChange={(next) => void handleValueChange(next)}
            />
          )}
        />
        {isDesktop && notice && (
          <div
            role="status"
            className="flex items-start gap-2 bg-warning-soft px-4 py-2.5 text-meta text-warning last:rounded-b-md"
          >
            <TriangleAlert size={14} strokeWidth={1.6} aria-hidden className="mt-0.5 shrink-0" />
            <span>{notice.message}</span>
          </div>
        )}
      </SettingsGroup>
      {activeError && (
        <div role="alert" className="rounded-sm bg-danger-soft px-3 py-2 text-ui text-danger">
          {activeError}
        </div>
      )}
    </div>
  );
}
