import Plus from "~icons/lucide/plus";
import RotateCcw from "~icons/lucide/rotate-ccw";
import X from "~icons/lucide/x";
import { useState } from "react";

import { Button } from "@/lib/ui/button";
import { TextField } from "@/lib/ui/text-field";
import { SettingsGroup } from "@/shared/settings-group";
import type { IpcError } from "@/types/ipc-common";

export interface SecurityProtectedPathsGroupProps {
  patterns: readonly string[];
  defaultPatterns: readonly string[];
  disabled: boolean;
  statusNote?: string | null;
  error: IpcError | null;
  onAddPattern: (pattern: string) => void;
  onRemovePattern: (pattern: string) => void;
  onResetPatterns: () => void;
}

export function SecurityProtectedPathsGroup({
  patterns,
  defaultPatterns,
  disabled,
  statusNote = null,
  error,
  onAddPattern,
  onRemovePattern,
  onResetPatterns,
}: SecurityProtectedPathsGroupProps) {
  const [newPattern, setNewPattern] = useState("");

  function handleAdd() {
    if (disabled) return;
    const trimmed = newPattern.trim();
    if (!trimmed) return;
    onAddPattern(trimmed);
    setNewPattern("");
  }

  return (
    <div data-security-group="protected-paths" className="space-y-2">
      <SettingsGroup
        title="敏感文件保护"
        action={
          <Button
            variant="plain"
            size="sm"
            className="px-2"
            disabled={disabled || defaultPatterns.length === 0}
            onClick={onResetPatterns}
          >
            <RotateCcw size={13} strokeWidth={1.6} aria-hidden />
            <span>恢复默认</span>
          </Button>
        }
      >
        {statusNote && (
          <div className="px-4 py-3 text-ui text-fg-secondary" role="status">
            {statusNote}
          </div>
        )}
        <div className="space-y-3 p-4">
          <p className="text-meta text-fg-secondary">
            任何权限模式下均禁止读写命中以下模式的文件，高危破坏性命令始终拦截。
          </p>

          <div className="flex items-center gap-2">
            <TextField
              width="fill"
              mono
              aria-label="新增敏感文件保护路径"
              value={newPattern}
              disabled={disabled}
              onChange={(event) => setNewPattern(event.target.value)}
              onKeyDown={(event) => {
                if (event.key === "Enter" && !event.nativeEvent.isComposing) {
                  event.preventDefault();
                  handleAdd();
                }
              }}
              placeholder="输入 glob 路径模式，如 **/*.secret"
            />
            <Button
              variant="outline"
              size="md"
              className="shrink-0"
              disabled={disabled || newPattern.trim() === ""}
              onClick={handleAdd}
            >
              <Plus size={14} strokeWidth={1.6} aria-hidden />
              <span>添加</span>
            </Button>
          </div>

          {patterns.length === 0 ? (
            <p className="px-0.5 text-meta text-fg-secondary">未配置敏感文件保护路径</p>
          ) : (
            <ul aria-label="敏感文件保护路径列表" className="flex flex-wrap gap-1.5">
              {patterns.map((pattern) => (
                <li
                  key={pattern}
                  className="inline-flex max-w-full items-center gap-1 rounded-xs border border-hairline bg-surface-raised py-1 pr-1 pl-2"
                >
                  <span className="truncate font-mono text-meta text-fg">{pattern}</span>
                  <Button
                    variant="plain"
                    size="icon-xs"
                    aria-label={`移除保护路径 ${pattern}`}
                    title="移除"
                    className="shrink-0 text-fg-secondary hover:text-danger"
                    disabled={disabled}
                    onClick={() => onRemovePattern(pattern)}
                  >
                    <X size={12} strokeWidth={1.6} aria-hidden />
                  </Button>
                </li>
              ))}
            </ul>
          )}
        </div>
      </SettingsGroup>
      {error && (
        <div role="alert" className="rounded-sm bg-danger-soft px-3 py-2 text-ui text-danger">
          {error.message}
        </div>
      )}
    </div>
  );
}
