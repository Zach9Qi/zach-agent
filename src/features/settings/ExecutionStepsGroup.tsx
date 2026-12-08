import { Gauge } from "lucide-react";
import { useState } from "react";

import { Button } from "@/lib/ui/button";
import { SettingsGroup, SettingsRow } from "@/lib/ui/settings-group";
import { Switch } from "@/lib/ui/switch";
import { TextField } from "@/lib/ui/text-field";
import { normalizeIpcError } from "@/services/chat";
import type { IpcError } from "@/types/ipc-common";
import type { RuntimeStatusDto } from "@/types/ipc-provider";

const MIN_MAX_STEPS = 1;
const MAX_MAX_STEPS = 1000;

export interface ExecutionStepsGroupProps {
  isDesktop: boolean;
  runtimeStatus: RuntimeStatusDto | null;
  runtimeLoading: boolean;
  onSetMaxSteps: (maxSteps: number | null) => Promise<void>;
}

function parseMaxStepsInput(
  raw: string,
): { ok: true; value: number } | { ok: false; message: string } {
  const trimmed = raw.trim();
  if (!/^\d+$/.test(trimmed)) {
    return {
      ok: false,
      message: `步数上限须为 ${MIN_MAX_STEPS} 到 ${MAX_MAX_STEPS} 之间的整数`,
    };
  }
  const parsed = Number(trimmed);
  if (!Number.isSafeInteger(parsed) || parsed < MIN_MAX_STEPS || parsed > MAX_MAX_STEPS) {
    return {
      ok: false,
      message: `步数上限须为 ${MIN_MAX_STEPS} 到 ${MAX_MAX_STEPS} 之间的整数`,
    };
  }
  return { ok: true, value: parsed };
}

export function ExecutionStepsGroup({
  isDesktop,
  runtimeStatus,
  runtimeLoading,
  onSetMaxSteps,
}: ExecutionStepsGroupProps) {
  const persistedMaxSteps = runtimeStatus?.maxSteps ?? null;
  const hasRuntime = runtimeStatus !== null;
  const sourceKey = `${hasRuntime ? "1" : "0"}:${persistedMaxSteps ?? "null"}`;
  const [draft, setDraft] = useState<{
    sourceKey: string;
    unlimited: boolean;
    stepsInput: string;
  } | null>(null);
  const [saving, setSaving] = useState(false);
  const [error, setError] = useState<IpcError | null>(null);
  const [feedback, setFeedback] = useState<string | null>(null);

  // 以上游 runtimeStatus 版本为作用域派生本地草稿态，上游变化时自动回落最新持久化值，零渲染期 setState。
  const activeDraft = draft && draft.sourceKey === sourceKey ? draft : null;
  const unlimited = activeDraft ? activeDraft.unlimited : persistedMaxSteps === null;
  const stepsInput = activeDraft
    ? activeDraft.stepsInput
    : persistedMaxSteps !== null
      ? String(persistedMaxSteps)
      : "";

  const configReady = isDesktop && hasRuntime;

  async function handleToggleUnlimited() {
    if (!configReady || saving) return;
    setError(null);
    setFeedback(null);
    if (unlimited) {
      setDraft({ sourceKey, unlimited: false, stepsInput });
      return;
    }
    setDraft({ sourceKey, unlimited: true, stepsInput });
    setSaving(true);
    try {
      await onSetMaxSteps(null);
      setFeedback("已设为不限");
    } catch (err) {
      setDraft({ sourceKey, unlimited: persistedMaxSteps === null, stepsInput });
      setError(normalizeIpcError(err));
    } finally {
      setSaving(false);
    }
  }

  async function handleSaveSteps() {
    if (!configReady || saving || unlimited) return;
    const parsed = parseMaxStepsInput(stepsInput);
    if (!parsed.ok) {
      setError({ code: "INVALID_INPUT", message: parsed.message, retryable: false });
      setFeedback(null);
      return;
    }
    setSaving(true);
    setError(null);
    setFeedback(null);
    try {
      await onSetMaxSteps(parsed.value);
      setDraft({ sourceKey, unlimited: false, stepsInput: String(parsed.value) });
      setFeedback(`已保存为 ${parsed.value} 步`);
    } catch (err) {
      setError(normalizeIpcError(err));
    } finally {
      setSaving(false);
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
        title="执行"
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
          kind={unlimited ? "action" : "field"}
          label="单轮步数上限"
          icon={<Gauge size={16} strokeWidth={1.6} aria-hidden />}
          control={(ids) => (
            <div className="flex items-center gap-2">
              <Switch
                {...(unlimited ? ids : {})}
                label="不限"
                checked={unlimited}
                disabled={!configReady || saving}
                onCheckedChange={() => void handleToggleUnlimited()}
              />
              {!unlimited && (
                <>
                  <TextField
                    {...ids}
                    width="compact"
                    inputMode="numeric"
                    value={stepsInput}
                    disabled={!configReady || saving}
                    onChange={(event) => {
                      setDraft({ sourceKey, unlimited: false, stepsInput: event.target.value });
                      setError(null);
                      setFeedback(null);
                    }}
                    onKeyDown={(event) => {
                      if (event.key === "Enter") {
                        event.preventDefault();
                        void handleSaveSteps();
                      }
                    }}
                    placeholder="1–1000"
                  />
                  <Button
                    variant="outline"
                    size="md"
                    disabled={!configReady || saving}
                    onClick={() => void handleSaveSteps()}
                  >
                    {saving ? "保存中..." : "保存"}
                  </Button>
                </>
              )}
            </div>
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
