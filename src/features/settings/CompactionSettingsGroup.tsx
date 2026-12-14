import Minimize2 from "~icons/lucide/minimize-2";
import SlidersHorizontal from "~icons/lucide/sliders-horizontal";
import { useEffect, useRef, useState } from "react";

import { parseBoundedIntInput } from "@/lib/format";
import { Button } from "@/lib/ui/button";
import { Switch } from "@/lib/ui/switch";
import { TextField } from "@/lib/ui/text-field";
import { normalizeIpcError } from "@/services/chat";
import { SettingsGroup, SettingsRow } from "@/shared/settings-group";
import type { IpcError } from "@/types/ipc-common";
import type { RuntimeStatusDto, SetCompactionSettingsInput } from "@/types/ipc-provider";

const MIN_THRESHOLD = 50;
const MAX_THRESHOLD = 85;
const DEFAULT_THRESHOLD = 85;

export interface CompactionSettingsGroupProps {
  isDesktop: boolean;
  runtimeStatus: RuntimeStatusDto | null;
  runtimeLoading: boolean;
  onSetCompactionSettings: (
    input: SetCompactionSettingsInput,
  ) => Promise<RuntimeStatusDto | undefined>;
}

export function CompactionSettingsGroup({
  isDesktop,
  runtimeStatus,
  runtimeLoading,
  onSetCompactionSettings,
}: CompactionSettingsGroupProps) {
  const hasRuntime = runtimeStatus !== null;
  const persistedEnabled = runtimeStatus?.autoCompactEnabled ?? true;
  const persistedThreshold = runtimeStatus?.autoCompactThresholdPercent ?? DEFAULT_THRESHOLD;
  const sourceKey = `${hasRuntime ? "1" : "0"}:${persistedEnabled ? "1" : "0"}:${persistedThreshold}`;

  const [committed, setCommitted] = useState<{
    sourceKey: string;
    enabled: boolean;
    threshold: number;
  } | null>(null);
  const [thresholdDraft, setThresholdDraft] = useState<{ key: string; value: string } | null>(null);
  const [pendingEnabled, setPendingEnabled] = useState<boolean | null>(null);
  const [savingMode, setSavingMode] = useState<"toggle" | "threshold" | null>(null);
  const [error, setError] = useState<IpcError | null>(null);
  const [feedback, setFeedback] = useState<string | null>(null);
  const mountedRef = useRef(true);

  useEffect(() => {
    mountedRef.current = true;
    return () => {
      mountedRef.current = false;
    };
  }, []);

  // 以上游 runtimeStatus 版本为作用域派生本地提交态与输入草稿，上游刷新时自动回落最新持久化值。
  const activeCommitted = committed && committed.sourceKey === sourceKey ? committed : null;
  const effectiveEnabled = activeCommitted ? activeCommitted.enabled : persistedEnabled;
  const effectiveThreshold = activeCommitted ? activeCommitted.threshold : persistedThreshold;
  const enabled = pendingEnabled ?? effectiveEnabled;
  const thresholdDraftKey = `${sourceKey}:${effectiveThreshold}`;
  const thresholdInput =
    thresholdDraft && thresholdDraft.key === thresholdDraftKey
      ? thresholdDraft.value
      : String(effectiveThreshold);

  const configReady = isDesktop && hasRuntime;
  const saving = savingMode !== null;

  async function handleToggleEnabled(next: boolean) {
    if (!configReady || saving) return;
    setError(null);
    setFeedback(null);
    setPendingEnabled(next);
    setSavingMode("toggle");
    try {
      const updated = await onSetCompactionSettings({
        autoCompactEnabled: next,
        autoCompactThresholdPercent: effectiveThreshold,
      });
      if (!mountedRef.current) return;
      setCommitted({
        sourceKey,
        enabled: updated?.autoCompactEnabled ?? next,
        threshold: updated?.autoCompactThresholdPercent ?? effectiveThreshold,
      });
    } catch (err) {
      if (mountedRef.current) setError(normalizeIpcError(err));
    } finally {
      if (mountedRef.current) {
        setPendingEnabled(null);
        setSavingMode(null);
      }
    }
  }

  async function handleSaveThreshold() {
    if (!configReady || saving || !enabled) return;
    const parsed = parseBoundedIntInput(thresholdInput, {
      min: MIN_THRESHOLD,
      max: MAX_THRESHOLD,
      fieldLabel: "自动压缩触发阈值",
    });
    if (!parsed.ok) {
      setError({ code: "INVALID_INPUT", message: parsed.message, retryable: false });
      setFeedback(null);
      return;
    }
    setSavingMode("threshold");
    setError(null);
    setFeedback(null);
    try {
      const updated = await onSetCompactionSettings({
        autoCompactEnabled: true,
        autoCompactThresholdPercent: parsed.value,
      });
      if (!mountedRef.current) return;
      const savedThreshold = updated?.autoCompactThresholdPercent ?? parsed.value;
      setCommitted({
        sourceKey,
        enabled: updated?.autoCompactEnabled ?? true,
        threshold: savedThreshold,
      });
      setThresholdDraft({ key: `${sourceKey}:${savedThreshold}`, value: String(savedThreshold) });
      setFeedback(`已保存为 ${savedThreshold}%`);
    } catch (err) {
      if (mountedRef.current) setError(normalizeIpcError(err));
    } finally {
      if (mountedRef.current) setSavingMode(null);
    }
  }

  const statusNote = !isDesktop
    ? "桌面应用中可用"
    : runtimeLoading && !hasRuntime
      ? "正在读取配置"
      : null;

  return (
    <div className="space-y-2">
      <SettingsGroup
        title="上下文压缩"
        action={
          feedback ? (
            <span role="status" className="text-meta text-fg-secondary">
              {feedback}
            </span>
          ) : undefined
        }
      >
        {statusNote && (
          <div className="px-4 py-3 text-ui text-fg-secondary" role="status">
            {statusNote}
          </div>
        )}
        <SettingsRow
          label="自动压缩上下文"
          icon={<Minimize2 size={16} strokeWidth={1.6} aria-hidden />}
          control={(ids) => (
            <Switch
              {...ids}
              checked={enabled}
              disabled={!configReady || saving}
              onCheckedChange={(next) => void handleToggleEnabled(next)}
            />
          )}
        />
        {enabled && (
          <SettingsRow
            label="自动压缩触发阈值"
            icon={<SlidersHorizontal size={16} strokeWidth={1.6} aria-hidden />}
            control={(ids) => (
              <div className="flex items-center gap-2">
                <div className="flex items-center gap-1.5">
                  <TextField
                    {...ids}
                    width="compact"
                    inputMode="numeric"
                    value={thresholdInput}
                    disabled={!configReady || saving}
                    onChange={(event) => {
                      setThresholdDraft({ key: thresholdDraftKey, value: event.target.value });
                      setError(null);
                      setFeedback(null);
                    }}
                    onKeyDown={(event) => {
                      if (event.key === "Enter" && !event.nativeEvent.isComposing) {
                        event.preventDefault();
                        void handleSaveThreshold();
                      }
                    }}
                    placeholder="50–85"
                  />
                  <span className="text-ui text-fg-secondary select-none" aria-hidden>
                    %
                  </span>
                </div>
                <Button
                  variant="outline"
                  size="md"
                  aria-label={savingMode === "threshold" ? "正在保存阈值" : "保存阈值"}
                  disabled={!configReady || saving}
                  onClick={() => void handleSaveThreshold()}
                >
                  {savingMode === "threshold" ? "保存中..." : "保存"}
                </Button>
              </div>
            )}
          />
        )}
      </SettingsGroup>
      {error && (
        <div role="alert" className="rounded-sm bg-danger-soft px-3 py-2 text-ui text-danger">
          {error.message}
        </div>
      )}
    </div>
  );
}
