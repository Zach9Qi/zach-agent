import { Plus, RotateCcw, X } from "lucide-react";
import { useState } from "react";

import { Button } from "@/lib/ui/button";
import { SettingsGroup } from "@/lib/ui/settings-group";

export interface SecurityDeniedPathsGroupProps {
  patterns: readonly string[];
  defaultPatterns: readonly string[];
  disabled: boolean;
  statusText?: string | null;
  onAddPattern: (pattern: string) => void;
  onRemovePattern: (pattern: string) => void;
  onResetPatterns: () => void;
}

export function SecurityDeniedPathsGroup({
  patterns,
  defaultPatterns,
  disabled,
  statusText = null,
  onAddPattern,
  onRemovePattern,
  onResetPatterns,
}: SecurityDeniedPathsGroupProps) {
  const [newDeniedPattern, setNewDeniedPattern] = useState("");

  function handleAdd() {
    const trimmed = newDeniedPattern.trim();
    if (!trimmed) return;
    onAddPattern(trimmed);
    setNewDeniedPattern("");
  }

  return (
    <SettingsGroup
      title="禁止访问的路径"
      action={
        <div className="flex items-center gap-2">
          {statusText && (
            <span role="status" className="text-meta text-fg-secondary">
              {statusText}
            </span>
          )}
          <Button
            variant="plain"
            className="h-7 gap-1 px-2 text-meta"
            disabled={disabled || defaultPatterns.length === 0}
            onClick={onResetPatterns}
          >
            <RotateCcw size={13} strokeWidth={1.6} aria-hidden />
            <span>恢复默认</span>
          </Button>
        </div>
      }
    >
      <div className="space-y-3 p-3.5">
        <div className="flex items-center gap-2">
          <input
            type="text"
            aria-label="新增禁止访问路径"
            value={newDeniedPattern}
            disabled={disabled}
            onChange={(event) => setNewDeniedPattern(event.target.value)}
            onKeyDown={(event) => {
              if (event.key === "Enter") {
                event.preventDefault();
                handleAdd();
              }
            }}
            placeholder="输入 glob 路径模式，如 **/*.secret"
            className="h-8 min-w-0 flex-1 rounded-sm border border-border-strong bg-surface-canvas px-2.5 font-mono text-meta text-fg placeholder:text-fg-tertiary focus-visible:ring-2 focus-visible:ring-accent focus-visible:outline-none disabled:pointer-events-none disabled:opacity-50"
          />
          <Button
            variant="outline"
            className="h-8 shrink-0 gap-1 px-3"
            disabled={disabled || newDeniedPattern.trim() === ""}
            onClick={handleAdd}
          >
            <Plus size={14} strokeWidth={1.6} aria-hidden />
            <span>添加</span>
          </Button>
        </div>

        {patterns.length === 0 ? (
          <p className="px-0.5 text-meta text-fg-secondary">未配置禁止访问的路径</p>
        ) : (
          <ul aria-label="禁止访问路径列表" className="flex flex-wrap gap-1.5">
            {patterns.map((pattern) => (
              <li
                key={pattern}
                className="inline-flex max-w-full items-center gap-1 rounded-xs border border-hairline bg-surface-canvas py-1 pr-1 pl-2"
              >
                <span className="truncate font-mono text-meta text-fg">{pattern}</span>
                <Button
                  variant="plain"
                  aria-label={`移除禁用路径 ${pattern}`}
                  title="移除"
                  className="size-5 shrink-0 rounded-xs text-fg-secondary hover:text-danger"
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
  );
}
