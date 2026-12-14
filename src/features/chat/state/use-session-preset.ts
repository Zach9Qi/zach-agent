import { useCallback, useEffect, useRef, useState } from "react";

import { normalizeIpcError } from "@/services/ipc-error";
import { listPresets, setSessionPreset } from "@/services/prompts";
import type { SessionSummaryDto } from "@/types/ipc-chat";
import type { IpcError } from "@/types/ipc-common";
import type { PresetSummaryDto } from "@/types/ipc-prompts";

import type { WorkspaceCoordPort } from "./chat-coordinator";

export interface UseSessionPresetOptions {
  isDesktop: boolean;
  sessions: readonly SessionSummaryDto[];
  activeSessionId: string | null;
  coord: WorkspaceCoordPort;
  onPresetPersisted: (updated: SessionSummaryDto) => void;
  onApplyDraftPresetDefaults?: (preset: PresetSummaryDto | null, reason: "init" | "user_select") => void;
}

export function useSessionPreset({
  isDesktop,
  sessions,
  activeSessionId,
  coord,
  onPresetPersisted,
  onApplyDraftPresetDefaults,
}: UseSessionPresetOptions) {
  const [presets, setPresets] = useState<PresetSummaryDto[]>([]);
  const [defaultPresetId, setDefaultPresetId] = useState<string | null>(null);
  const [presetsLoading, setPresetsLoading] = useState(isDesktop);
  const [presetsError, setPresetsError] = useState<IpcError | null>(null);
  // 空白新会话未手动覆盖时保持 null（沿用 defaultPresetId）；显式选择后记为 { value: string | null }，区分「未改」与「显式切回通用」。
  const [pendingNewPreset, setPendingNewPreset] = useState<{ value: string | null } | null>(null);
  const [saving, setSaving] = useState(false);
  const [saveError, setSaveError] = useState<IpcError | null>(null);

  const mountedRef = useRef(true);
  const loadSeqRef = useRef(0);
  const pendingNewPresetRef = useRef<{ value: string | null } | null>(null);
  const defaultPresetIdRef = useRef<string | null>(null);
  const presetsRef = useRef<PresetSummaryDto[]>([]);
  const savingRef = useRef(false);
  const onApplyDraftDefaultsRef = useRef(onApplyDraftPresetDefaults);

  useEffect(() => {
    onApplyDraftDefaultsRef.current = onApplyDraftPresetDefaults;
  }, [onApplyDraftPresetDefaults]);

  const applyLoadedPresets = useCallback(
    (result: { defaultPresetId?: string; presets: PresetSummaryDto[] }, reason: "init" | "refresh") => {
      const nextDefault = result.defaultPresetId?.trim() || null;
      presetsRef.current = result.presets;
      defaultPresetIdRef.current = nextDefault;
      setPresets(result.presets);
      setDefaultPresetId(nextDefault);
      setPresetsLoading(false);
      setPresetsError(null);

      if (
        reason === "init" &&
        pendingNewPresetRef.current === null &&
        coord.getActiveSessionId() === null &&
        !coord.isCurrentViewRunning() &&
        nextDefault !== null
      ) {
        const matched = result.presets.find((item) => item.id === nextDefault) ?? null;
        if (matched) {
          onApplyDraftDefaultsRef.current?.(matched, "init");
        }
      }
    },
    [coord],
  );

  useEffect(() => {
    mountedRef.current = true;
    if (!isDesktop) return;
    let cancelled = false;
    const seq = ++loadSeqRef.current;
    listPresets().then(
      (result) => {
        if (cancelled || !mountedRef.current || loadSeqRef.current !== seq) return;
        applyLoadedPresets(result, "init");
      },
      (err: unknown) => {
        if (cancelled || !mountedRef.current || loadSeqRef.current !== seq) return;
        setPresetsLoading(false);
        setPresetsError(normalizeIpcError(err));
      },
    );
    return () => {
      cancelled = true;
      mountedRef.current = false;
      loadSeqRef.current += 1;
    };
  }, [applyLoadedPresets, isDesktop]);

  const refreshPresets = useCallback(() => {
    if (!isDesktop) return;
    const seq = ++loadSeqRef.current;
    setPresetsLoading(true);
    listPresets().then(
      (result) => {
        if (!mountedRef.current || loadSeqRef.current !== seq) return;
        applyLoadedPresets(result, "refresh");
      },
      (err: unknown) => {
        if (!mountedRef.current || loadSeqRef.current !== seq) return;
        setPresetsLoading(false);
        setPresetsError(normalizeIpcError(err));
      },
    );
  }, [applyLoadedPresets, isDesktop]);

  const resetPendingPreset = useCallback(() => {
    pendingNewPresetRef.current = null;
    setPendingNewPreset(null);
    setSaveError(null);
  }, []);

  const clearPresetError = useCallback(() => {
    setSaveError(null);
  }, []);

  const isPresetSaving = useCallback(() => savingRef.current, []);

  const hasExplicitNewPreset = useCallback(() => pendingNewPresetRef.current !== null, []);

  const getPendingNewPresetId = useCallback(
    (): string | null =>
      pendingNewPresetRef.current !== null
        ? pendingNewPresetRef.current.value
        : defaultPresetIdRef.current,
    [],
  );

  const selectPreset = useCallback(
    async (nextPresetId: string | null): Promise<boolean> => {
      if (!isDesktop || savingRef.current) return false;
      if (coord.isCurrentViewRunning()) return false;
      coord.markUserActed();
      const targetSessionId = coord.getActiveSessionId();

      if (targetSessionId === null) {
        const currentEffective =
          pendingNewPresetRef.current !== null
            ? pendingNewPresetRef.current.value
            : defaultPresetIdRef.current;
        if (nextPresetId === currentEffective) {
          setSaveError(null);
          return true;
        }
        const nextOverride = { value: nextPresetId };
        pendingNewPresetRef.current = nextOverride;
        setPendingNewPreset(nextOverride);
        setSaveError(null);
        const matched =
          nextPresetId !== null
            ? (presetsRef.current.find((item) => item.id === nextPresetId) ?? null)
            : null;
        onApplyDraftDefaultsRef.current?.(matched, "user_select");
        return true;
      }

      const currentSession = sessions.find((item) => item.id === targetSessionId);
      const currentPersisted = currentSession?.presetId ?? null;
      if (nextPresetId === currentPersisted) {
        setSaveError(null);
        return true;
      }

      savingRef.current = true;
      setSaving(true);
      setSaveError(null);
      try {
        const updated = await setSessionPreset({
          sessionId: targetSessionId,
          presetId: nextPresetId,
        });
        if (!mountedRef.current) return false;
        onPresetPersisted(updated);
        return true;
      } catch (err: unknown) {
        if (mountedRef.current && coord.isActiveSession(targetSessionId)) {
          setSaveError(normalizeIpcError(err));
        }
        return false;
      } finally {
        savingRef.current = false;
        if (mountedRef.current) {
          setSaving(false);
        }
      }
    },
    [coord, isDesktop, onPresetPersisted, sessions],
  );

  const activeSession =
    activeSessionId !== null ? sessions.find((item) => item.id === activeSessionId) : undefined;
  const currentPresetId: string | null =
    activeSessionId === null
      ? pendingNewPreset !== null
        ? pendingNewPreset.value
        : defaultPresetId
      : (activeSession?.presetId ?? null);

  return {
    presets,
    defaultPresetId,
    presetsLoading,
    presetsError,
    presetId: currentPresetId,
    saving,
    error: saveError,
    onSelect: selectPreset,
    onClearError: clearPresetError,
    refreshPresets,
    isPresetSaving,
    hasExplicitNewPreset,
    getPendingNewPresetId,
    resetPendingPreset,
  };
}
