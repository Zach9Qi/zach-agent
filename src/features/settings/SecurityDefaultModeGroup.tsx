import { SegmentedControl } from "@/lib/ui/segmented-control";
import { SettingsGroup, SettingsRow } from "@/shared/settings-group";
import type { ApprovalMode, IpcError } from "@/types/ipc-common";

import { APPROVAL_MODE_OPTIONS } from "./security-policy-draft";

export interface SecurityDefaultModeGroupProps {
  defaultMode: ApprovalMode;
  disabled: boolean;
  statusNote: string | null;
  error: IpcError | null;
  onModeChange: (nextMode: ApprovalMode) => void;
}

export function SecurityDefaultModeGroup({
  defaultMode,
  disabled,
  statusNote,
  error,
  onModeChange,
}: SecurityDefaultModeGroupProps) {
  return (
    <div data-security-group="mode" className="space-y-2">
      <SettingsGroup title="默认权限模式">
        {statusNote && (
          <div className="px-4 py-3 text-ui text-fg-secondary" role="status">
            {statusNote}
          </div>
        )}
        <SettingsRow
          kind="action"
          label="新会话默认权限模式"
          control={(ids) => (
            <SegmentedControl
              {...ids}
              aria-label="新会话默认权限模式"
              size="md"
              value={defaultMode}
              options={APPROVAL_MODE_OPTIONS}
              disabled={disabled}
              onValueChange={onModeChange}
            />
          )}
        />
      </SettingsGroup>
      {error && (
        <div role="alert" className="rounded-sm bg-danger-soft px-3 py-2 text-ui text-danger">
          {error.message}
        </div>
      )}
    </div>
  );
}
