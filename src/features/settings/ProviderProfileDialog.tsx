import { useEffect, useRef, useState, type FormEvent } from "react";

import { Button } from "@/lib/ui/button";
import { Dialog } from "@/lib/ui/dialog";
import { normalizeIpcError } from "@/services/chat";
import type { IpcError } from "@/types/ipc-common";
import type {
  ProviderPresetDto,
  ProviderProfileDto,
  RuntimeStatusDto,
  SaveProviderProfileInput,
  SyncProviderModelsInput,
  SyncProviderModelsResult,
  TestProviderModelInput,
  TestProviderModelResult,
} from "@/types/ipc-provider";

import {
  addManualModelToDraft,
  applyPresetChangeToDraft,
  applyProtocolChangeToDraft,
  applySyncedModelsToDraft,
  buildSaveProfilePayload,
  buildSyncModelsPayload,
  createDraftFromProfile,
  getAdvancedFieldsVisibility,
  hasCustomOriginChanged,
  ORIGIN_CHANGE_KEY_REQUIRED_MESSAGE,
  parseMaxOutputTokensInput,
  removeModelFromDraft,
  setModelContextWindowInput,
  shouldAutoRefreshAfterSave,
  validateDraftModelContextWindows,
  type ProfileDraft,
} from "./provider-profile-draft";
import { ProviderModelsGroup, type ModelWindowEditorState } from "./ProviderModelsGroup";
import { ProviderAdvancedGroup, ProviderConnectionGroup } from "./ProviderProfileFormSections";
import { useProfileDraftProbes } from "./use-profile-draft-probes";

export interface ProviderProfileSavedEvent {
  profileId: string;
  shouldRefresh: boolean;
}

export interface ProviderProfileDialogProps {
  initialDraft: ProfileDraft;
  providerPresets: readonly ProviderPresetDto[];
  existingProfileIds: readonly string[];
  existingProfileNames: readonly string[];
  liveProfile: ProviderProfileDto | null;
  activeProfileId: string | null;
  activeModel: string | null;
  configReady: boolean;
  onClose: () => void;
  onSaved: (event: ProviderProfileSavedEvent) => void;
  onSaveProfile: (input: SaveProviderProfileInput) => Promise<RuntimeStatusDto>;
  onSyncModels: (input: SyncProviderModelsInput) => Promise<SyncProviderModelsResult>;
  onKeyCleared?: (profileId: string) => void;
  onTestModel?: (input: TestProviderModelInput) => Promise<TestProviderModelResult>;
}

export function ProviderProfileDialog({
  initialDraft,
  providerPresets,
  existingProfileIds,
  existingProfileNames,
  liveProfile,
  activeProfileId,
  activeModel,
  configReady,
  onClose,
  onSaved,
  onSaveProfile,
  onSyncModels,
  onKeyCleared,
  onTestModel,
}: ProviderProfileDialogProps) {
  const [draft, setDraft] = useState<ProfileDraft>(initialDraft);
  const [advancedOpen, setAdvancedOpen] = useState(false);
  const [windowEditor, setWindowEditor] = useState<ModelWindowEditorState>({
    modelId: null,
    revealNonce: 0,
  });
  const [saving, setSaving] = useState(false);
  const [clearingKey, setClearingKey] = useState(false);
  const [syncing, setSyncing] = useState(false);
  const [dialogError, setDialogError] = useState<IpcError | null>(null);
  const [dialogFeedback, setDialogFeedback] = useState<string | null>(null);

  const mountedRef = useRef(true);

  useEffect(() => {
    mountedRef.current = true;
    return () => {
      mountedRef.current = false;
    };
  }, []);

  const effectiveKeyConfigured =
    draft.savedKeyConfigured && (liveProfile ? liveProfile.apiKeyConfigured : true);
  const editorBusy = saving || clearingKey || syncing;
  const fieldsDisabled = !configReady || editorBusy;
  const isCustom = draft.preset === "custom";

  const { activeProbeMap, canTestDraftModel, invalidateDialogProbes, handleTestDraftModel } =
    useProfileDraftProbes({
      draft,
      configReady,
      editorBusy,
      effectiveKeyConfigured,
      ...(onTestModel ? { onTestModel } : {}),
    });

  const needsKeyUpdateForOriginChange =
    !draft.isNew &&
    isCustom &&
    effectiveKeyConfigured &&
    hasCustomOriginChanged(draft.savedBaseUrl, draft.baseUrl) &&
    draft.apiKeyInput.trim() === "";

  const advancedVisibility = getAdvancedFieldsVisibility(draft.preset, draft.protocol);

  function handleClose() {
    if (editorBusy) return;
    onClose();
  }

  async function handleSyncModels() {
    if (!configReady || editorBusy || !draft.supportsModelListing) return;
    setSyncing(true);
    setDialogError(null);
    setDialogFeedback(null);

    try {
      const result = await onSyncModels(buildSyncModelsPayload(draft));
      if (!mountedRef.current) return;
      setDraft((prev) => applySyncedModelsToDraft(prev, result.models));
      setWindowEditor((prev) =>
        prev.modelId &&
        !result.models.includes(prev.modelId) &&
        !draft.customModels.includes(prev.modelId)
          ? { modelId: null, revealNonce: prev.revealNonce }
          : prev,
      );
      setDialogFeedback(`已同步 ${result.models.length} 个模型`);
    } catch (error) {
      if (!mountedRef.current) return;
      setDialogError(normalizeIpcError(error));
    } finally {
      if (mountedRef.current) {
        setSyncing(false);
      }
    }
  }

  async function handleSaveSubmit(event: FormEvent<HTMLFormElement>, activateAfterSave = false) {
    event.preventDefault();
    if (!configReady || editorBusy) return;

    if (needsKeyUpdateForOriginChange) {
      setDialogError({
        code: "INVALID_INPUT",
        message: ORIGIN_CHANGE_KEY_REQUIRED_MESSAGE,
        retryable: false,
      });
      setDialogFeedback(null);
      return;
    }

    let maxOutputTokens: number | null = null;
    if (draft.protocol === "anthropic_messages") {
      const parsed = parseMaxOutputTokensInput(draft.maxOutputTokensInput);
      if (!parsed.ok) {
        setAdvancedOpen(true);
        setDialogError({
          code: "INVALID_INPUT",
          message: parsed.message,
          retryable: false,
        });
        setDialogFeedback(null);
        return;
      }
      maxOutputTokens = parsed.value;
    }

    const parsedContextWindows = validateDraftModelContextWindows(draft);
    if (!parsedContextWindows.ok) {
      setWindowEditor((prev) => ({
        modelId: parsedContextWindows.modelId,
        revealNonce: prev.revealNonce + 1,
      }));
      setDialogError({
        code: "INVALID_INPUT",
        message: parsedContextWindows.message,
        retryable: false,
      });
      setDialogFeedback(null);
      return;
    }

    setSaving(true);
    setDialogError(null);
    setDialogFeedback(null);

    try {
      const payload = buildSaveProfilePayload(draft, {
        activate: activateAfterSave || draft.isNew || draft.id === activeProfileId,
        maxOutputTokens,
        modelContextWindows: parsedContextWindows.value,
        savedKeyConfigured: effectiveKeyConfigured,
      });
      const updatedStatus = await onSaveProfile(payload);
      const savedProfile = updatedStatus.profiles.find((profile) => profile.id === payload.id);
      const shouldRefresh = shouldAutoRefreshAfterSave(draft, payload, savedProfile);
      // 保存成功后由父级立即卸载本弹窗以彻底销毁临时草稿，绝不在内存中滞留明文密钥。
      onSaved({ profileId: payload.id, shouldRefresh });
    } catch (error) {
      setDialogError(normalizeIpcError(error));
    } finally {
      setSaving(false);
    }
  }

  async function handleClearApiKey() {
    if (draft.isNew || !configReady || editorBusy || !effectiveKeyConfigured) return;

    setClearingKey(true);
    setDialogError(null);
    setDialogFeedback(null);

    const snapshot: ProfileDraft = liveProfile
      ? createDraftFromProfile(liveProfile, activeProfileId, activeModel)
      : draft;

    try {
      await onSaveProfile(buildSaveProfilePayload(snapshot, { clearApiKey: true }));
      if (!mountedRef.current) return;
      invalidateDialogProbes(false);
      onKeyCleared?.(draft.id);
      setDraft((prev) => ({ ...prev, apiKeyInput: "", savedKeyConfigured: false }));
      setDialogError(null);
      setDialogFeedback("已清除密钥");
    } catch (error) {
      if (!mountedRef.current) return;
      setDialogError(normalizeIpcError(error));
    } finally {
      if (mountedRef.current) {
        setClearingKey(false);
      }
    }
  }

  return (
    <Dialog
      open
      size="lg"
      title={draft.isNew ? "添加服务商" : `编辑服务商：${draft.name || draft.id}`}
      closeDisabled={editorBusy}
      onClose={handleClose}
      onSubmit={(event) => void handleSaveSubmit(event)}
      footer={
        <div className="space-y-2.5">
          {dialogError && (
            <div role="alert" className="rounded-sm bg-danger-soft px-3 py-2 text-ui text-danger">
              {dialogError.message}
            </div>
          )}
          <div className="flex items-center justify-between gap-3">
            <div className="min-w-0 flex-1">
              {dialogFeedback && (
                <p role="status" className="text-meta text-fg-secondary">
                  {dialogFeedback}
                </p>
              )}
            </div>
            <div className="flex shrink-0 items-center gap-2">
              <Button variant="outline" size="md" disabled={editorBusy} onClick={handleClose}>
                取消
              </Button>
              <Button
                type="submit"
                variant="ink"
                size="md"
                className="px-4"
                disabled={fieldsDisabled}
              >
                {saving ? "保存中..." : "保存配置"}
              </Button>
            </div>
          </div>
        </div>
      }
    >
      <div className="space-y-5">
        <ProviderConnectionGroup
          draft={draft}
          providerPresets={providerPresets}
          effectiveKeyConfigured={effectiveKeyConfigured}
          disabled={fieldsDisabled}
          clearingKey={clearingKey}
          onPresetChange={(nextPreset) => {
            invalidateDialogProbes();
            setWindowEditor((prev) => ({ modelId: null, revealNonce: prev.revealNonce }));
            setDraft((prev) =>
              applyPresetChangeToDraft(
                prev,
                nextPreset,
                providerPresets,
                existingProfileIds,
                existingProfileNames,
              ),
            );
            setDialogError(null);
            setDialogFeedback(null);
          }}
          onNameChange={(name) => {
            setDraft((prev) => ({ ...prev, name }));
            setDialogFeedback(null);
          }}
          onProtocolChange={(nextProtocol) => {
            invalidateDialogProbes();
            setDraft((prev) => applyProtocolChangeToDraft(prev, nextProtocol));
            setDialogError(null);
            setDialogFeedback(null);
          }}
          onBaseUrlChange={(baseUrl) => {
            invalidateDialogProbes();
            setDraft((prev) => ({ ...prev, baseUrl }));
            setDialogError(null);
            setDialogFeedback(null);
          }}
          onApiKeyChange={(apiKeyInput) => {
            invalidateDialogProbes();
            setDraft((prev) => ({ ...prev, apiKeyInput }));
            setDialogError(null);
            setDialogFeedback(null);
          }}
          onClearApiKey={() => void handleClearApiKey()}
        />

        <ProviderModelsGroup
          draft={draft}
          configReady={configReady}
          editorBusy={editorBusy}
          syncing={syncing}
          probeStates={activeProbeMap}
          canTestModel={canTestDraftModel}
          windowEditor={windowEditor}
          onSyncModels={() => void handleSyncModels()}
          onAddManualModel={(modelId) => {
            setDraft((prev) => addManualModelToDraft(prev, modelId));
            setDialogFeedback(null);
          }}
          onRemoveModel={(modelId) => {
            setDraft((prev) => removeModelFromDraft(prev, modelId));
            setWindowEditor((prev) =>
              prev.modelId === modelId ? { modelId: null, revealNonce: prev.revealNonce } : prev,
            );
          }}
          onSelectPreferredModel={(modelId) => {
            setDraft((prev) => ({ ...prev, preferredModel: modelId }));
          }}
          onToggleWindowEditor={(modelId) => {
            setWindowEditor((prev) => ({ modelId, revealNonce: prev.revealNonce }));
          }}
          onChangeModelContextWindow={(modelId, rawValue) => {
            setDraft((prev) => setModelContextWindowInput(prev, modelId, rawValue));
            setDialogError(null);
            setDialogFeedback(null);
          }}
          {...(onTestModel
            ? {
                onTestModel: (modelId: string) => void handleTestDraftModel(modelId),
              }
            : {})}
        />

        <ProviderAdvancedGroup
          draft={draft}
          visibility={advancedVisibility}
          open={advancedOpen}
          disabled={fieldsDisabled}
          onToggleOpen={() => setAdvancedOpen((prev) => !prev)}
          onAuthModeChange={(authMode) => {
            invalidateDialogProbes();
            setDraft((prev) => ({ ...prev, authMode }));
            setDialogFeedback(null);
          }}
          onMaxOutputTokensChange={(maxOutputTokensInput) => {
            setDraft((prev) => ({ ...prev, maxOutputTokensInput }));
            setDialogError(null);
            setDialogFeedback(null);
          }}
          onIncludeUsageChange={(includeUsage) => {
            setDraft((prev) => ({ ...prev, includeUsage }));
            setDialogFeedback(null);
          }}
        />
      </div>
    </Dialog>
  );
}
