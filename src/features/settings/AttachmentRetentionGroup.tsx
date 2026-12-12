import { Image } from "lucide-react";
import { useEffect, useMemo, useRef, useState } from "react";

import { Select, type SelectOption } from "@/lib/ui/select";
import { normalizeIpcError } from "@/services/chat";
import { SettingsGroup, SettingsRow } from "@/shared/settings-group";
import type { IpcError } from "@/types/ipc-common";
import type { RuntimeStatusDto } from "@/types/ipc-provider";

const DEFAULT_RETENTION_DAYS = 30;
const BASE_RETENTION_OPTIONS: readonly SelectOption<string>[] = [
  { value: "7", label: "7 天" },
  { value: "30", label: "30 天" },
  { value: "90", label: "90 天" },
  { value: "0", label: "永久保留" },
];

export interface AttachmentRetentionGroupProps {
  isDesktop: boolean;
  runtimeStatus: RuntimeStatusDto | null;
  runtimeLoading: boolean;
  onSetAttachmentRetentionDays: (retentionDays: number) => Promise<RuntimeStatusDto | undefined>;
}

export function AttachmentRetentionGroup({
  isDesktop,
  runtimeStatus,
  runtimeLoading,
  onSetAttachmentRetentionDays,
}: AttachmentRetentionGroupProps) {
  const hasRuntime = runtimeStatus !== null;
  const persistedDays = runtimeStatus?.attachmentRetentionDays ?? DEFAULT_RETENTION_DAYS;
  const sourceKey = `${hasRuntime ? "1" : "0"}:${persistedDays}`;

  const [committed, setCommitted] = useState<{ sourceKey: string; days: number } | null>(null);
  const [pendingValue, setPendingValue] = useState<string | null>(null);
  const [error, setError] = useState<IpcError | null>(null);
  const mountedRef = useRef(true);

  useEffect(() => {
    mountedRef.current = true;
    return () => {
      mountedRef.current = false;
    };
  }, []);

  const effectiveDays = committed && committed.sourceKey === sourceKey ? committed.days : persistedDays;
  const displayValue = pendingValue ?? String(effectiveDays);
  const ready = isDesktop && hasRuntime;
  const saving = pendingValue !== null;

  const options = useMemo<readonly SelectOption<string>[]>(() => {
    if (BASE_RETENTION_OPTIONS.some((opt) => opt.value === String(effectiveDays))) {
      return BASE_RETENTION_OPTIONS;
    }
    return [...BASE_RETENTION_OPTIONS, { value: String(effectiveDays), label: `${effectiveDays} 天` }];
  }, [effectiveDays]);

  async function handleValueChange(nextValue: string) {
    if (!ready || saving) return;
    const nextDays = Number(nextValue);
    if (!Number.isInteger(nextDays) || nextDays === effectiveDays) return;
    setError(null);
    setPendingValue(nextValue);
    try {
      const updated = await onSetAttachmentRetentionDays(nextDays);
      if (mountedRef.current) {
        setCommitted({ sourceKey, days: updated?.attachmentRetentionDays ?? nextDays });
      }
    } catch (err) {
      if (mountedRef.current) setError(normalizeIpcError(err));
    } finally {
      if (mountedRef.current) setPendingValue(null);
    }
  }

  const statusNote = !isDesktop
    ? "桌面应用中可用"
    : runtimeLoading && !hasRuntime
      ? "正在读取配置"
      : null;

  return (
    <div className="space-y-2">
      <SettingsGroup title="图片附件">
        {statusNote && (
          <div className="px-4 py-3 text-ui text-fg-secondary" role="status">
            {statusNote}
          </div>
        )}
        <SettingsRow
          label="图片保留期限"
          icon={<Image size={16} strokeWidth={1.6} aria-hidden />}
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
      </SettingsGroup>
      {error && (
        <div role="alert" className="rounded-sm bg-danger-soft px-3 py-2 text-ui text-danger">
          {error.message}
        </div>
      )}
    </div>
  );
}
