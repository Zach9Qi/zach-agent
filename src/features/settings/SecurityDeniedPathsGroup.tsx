import { RotateCcw, X } from "lucide-react";
import { useState } from "react";

import { Button } from "@/lib/ui/button";
import { SettingsGroup, SettingsRow } from "@/lib/ui/settings-group";

export interface SecurityDeniedPathsGroupProps {
  patterns: readonly string[];
  defaultPatterns: readonly string[];
  disabled: boolean;
  onAddPattern: (pattern: string) => void;
  onRemovePattern: (pattern: string) => void;
  onResetPatterns: () => void;
}

export function SecurityDeniedPathsGroup({
  patterns,
  defaultPatterns,
  disabled,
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
    <SettingsGroup title="敏感路径禁用模式">
      <SettingsRow
        label="新增禁用路径"
        description="同步下发至文件沙箱、受控终端与策略引擎三层拦截"
        control={(ids) => (
          <div className="flex items-center gap-1.5">
            <input
              {...ids}
              type="text"
              value={newDeniedPattern}
              disabled={disabled}
              onChange={(event) => setNewDeniedPattern(event.target.value)}
              onKeyDown={(event) => {
                if (event.key === "Enter") {
                  event.preventDefault();
                  handleAdd();
                }
              }}
              placeholder="例如：**/*.secret"
              className="h-8 w-44 rounded-sm border border-border-strong bg-surface-canvas px-2.5 font-mono text-meta text-fg placeholder:text-fg-tertiary focus-visible:ring-2 focus-visible:ring-accent focus-visible:outline-none disabled:pointer-events-none disabled:opacity-50"
            />
            <Button
              variant="outline"
              className="h-8 px-3"
              disabled={disabled || newDeniedPattern.trim() === ""}
              onClick={handleAdd}
            >
              添加
            </Button>
          </div>
        )}
      />

      <div className="space-y-2 px-4 py-3">
        <div className="flex items-center justify-between gap-2">
          <span className="text-ui text-fg">当前禁用模式（{patterns.length}）</span>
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

        {patterns.length === 0 ? (
          <p className="text-meta text-fg-secondary">当前未配置敏感路径禁用模式。</p>
        ) : (
          <ul
            aria-label="禁用路径列表"
            className="max-h-[180px] divide-y divide-hairline overflow-y-auto rounded-sm bg-surface-canvas"
          >
            {patterns.map((pattern) => (
              <li
                key={pattern}
                className="flex items-center justify-between gap-2 px-3 py-1.5"
              >
                <span className="truncate font-mono text-meta text-fg">{pattern}</span>
                <Button
                  variant="plain"
                  aria-label={`移除禁用路径 ${pattern}`}
                  title="移除禁用路径"
                  className="size-6 rounded-xs text-fg-secondary hover:text-danger"
                  disabled={disabled}
                  onClick={() => onRemovePattern(pattern)}
                >
                  <X size={13} strokeWidth={1.6} aria-hidden />
                </Button>
              </li>
            ))}
          </ul>
        )}
      </div>
    </SettingsGroup>
  );
}
