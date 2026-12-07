import { ChevronRight } from "lucide-react";
import { useEffect, useId, useRef, useState, type FormEvent } from "react";

import { cn } from "@/lib/cn";
import { Button } from "@/lib/ui/button";
import { Dialog } from "@/lib/ui/dialog";
import { ProviderIcon } from "@/lib/ui/provider-icon";
import { Select, type SelectOption } from "@/lib/ui/select";
import { SettingsGroup, SettingsRow } from "@/lib/ui/settings-group";
import { normalizeIpcError } from "@/services/chat";
import type { IpcError } from "@/types/ipc-common";
import type {
  ProviderPresetDto,
  ProviderPresetId,
  ProviderProfileDto,
  RuntimeStatusDto,
  SaveProviderProfileInput,
  SyncProviderModelsInput,
  SyncProviderModelsResult,
  TestProviderModelInput,
  TestProviderModelResult,
} from "@/types/ipc-provider";

import type { ModelProbeState } from "./model-probe-state";
import {
  addManualModelToDraft,
  applyPresetChangeToDraft,
  applyProtocolChangeToDraft,
  applySyncedModelsToDraft,
  AUTH_MODE_OPTIONS,
  buildSaveProfilePayload,
  buildSyncModelsPayload,
  buildTestModelPayloadFromDraft,
  createDraftFromProfile,
  getAdvancedFieldsVisibility,
  hasCustomOriginChanged,
  ORIGIN_CHANGE_KEY_REQUIRED_MESSAGE,
  parseMaxOutputTokensInput,
  PROTOCOL_OPTIONS,
  PROTOCOL_SHORT_LABELS,
  PROVIDER_FIELD_CLASS,
  PROVIDER_INLINE_FIELD_CLASS,
  removeModelFromDraft,
  shouldAutoRefreshAfterSave,
  type ProfileDraft,
} from "./provider-profile-draft";
import { ProviderModelsGroup } from "./ProviderModelsGroup";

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
  const [saving, setSaving] = useState(false);
  const [clearingKey, setClearingKey] = useState(false);
  const [syncing, setSyncing] = useState(false);
  const [dialogError, setDialogError] = useState<IpcError | null>(null);
  const [dialogFeedback, setDialogFeedback] = useState<string | null>(null);

  const effectiveKeyConfigured =
    draft.savedKeyConfigured && (liveProfile ? liveProfile.apiKeyConfigured : true);

  const [probeBucket, setProbeBucket] = useState<{
    epoch: number;
    keyConfigured: boolean;
    map: Record<string, ModelProbeState>;
  }>({ epoch: 0, keyConfigured: effectiveKeyConfigured, map: {} });

  const advancedPanelId = useId();
  const advancedPanelRef = useRef<HTMLDivElement | null>(null);
  const mountedRef = useRef(true);
  const probeEpochRef = useRef(0);
  const latestKeyConfiguredRef = useRef(effectiveKeyConfigured);
  const probeSeqRef = useRef<Map<string, number>>(new Map());

  useEffect(() => {
    latestKeyConfiguredRef.current = effectiveKeyConfigured;
  });

  useEffect(() => {
    mountedRef.current = true;
    return () => {
      mountedRef.current = false;
    };
  }, []);

  useEffect(() => {
    if (!advancedOpen) return;
    advancedPanelRef.current?.scrollIntoView?.({ block: "nearest" });
  }, [advancedOpen]);

  // 任一连接参数变化时调用：严格递增单调纪元并清空旧展示桶，避免 A->B->A 改回时旧结果复活或迟到响应回写。
  function invalidateDialogProbes(nextKeyConfigured = effectiveKeyConfigured) {
    probeEpochRef.current += 1;
    setProbeBucket({
      epoch: probeEpochRef.current,
      keyConfigured: nextKeyConfigured,
      map: {},
    });
  }

  const activeProbeMap =
    probeBucket.keyConfigured === effectiveKeyConfigured ? probeBucket.map : {};

  const editorBusy = saving || clearingKey || syncing;
  const isCustom = draft.preset === "custom";
  const canTestDraftModel =
    Boolean(onTestModel) && (!isCustom || draft.baseUrl.trim() !== "");

  const needsKeyUpdateForOriginChange =
    !draft.isNew &&
    isCustom &&
    effectiveKeyConfigured &&
    hasCustomOriginChanged(draft.savedBaseUrl, draft.baseUrl) &&
    draft.apiKeyInput.trim() === "";

  const advancedVisibility = getAdvancedFieldsVisibility(draft.preset, draft.protocol);
  const advancedSummary =
    advancedVisibility.showAuthMode && advancedVisibility.showMaxOutputTokens
      ? "认证模式 · 最大输出 Token"
      : advancedVisibility.showMaxOutputTokens
        ? "最大输出 Token"
        : advancedVisibility.showIncludeUsage
          ? "流式用量统计"
          : "";

  const presetOptions: SelectOption<ProviderPresetId>[] = [
    ...providerPresets.map((preset) => ({ value: preset.id, label: preset.name })),
    { value: "custom", label: "自定义" },
  ];

  const providerDisplayName = isCustom
    ? "自定义"
    : (providerPresets.find((preset) => preset.id === draft.preset)?.name ??
      PROTOCOL_SHORT_LABELS[draft.protocol]);

  function handleClose() {
    if (editorBusy) return;
    onClose();
  }

  async function handleSyncModels() {
    if (!configReady || editorBusy || !draft.supportsModelListing) return;
    setSyncing(true);
    setDialogError(null);
    setDialogFeedback(null);

    const payload = buildSyncModelsPayload(draft);

    try {
      const result = await onSyncModels(payload);
      if (!mountedRef.current) return;
      setDraft((prev) => applySyncedModelsToDraft(prev, result.models));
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

  async function handleTestDraftModel(modelId: string) {
    if (!configReady || editorBusy || !canTestDraftModel || !onTestModel) return;
    const capturedEpoch = probeEpochRef.current;
    const capturedKeyConfigured = effectiveKeyConfigured;
    const seq = (probeSeqRef.current.get(modelId) ?? 0) + 1;
    probeSeqRef.current.set(modelId, seq);

    setProbeBucket((prev) => ({
      epoch: capturedEpoch,
      keyConfigured: capturedKeyConfigured,
      map: {
        ...(prev.epoch === capturedEpoch && prev.keyConfigured === capturedKeyConfigured
          ? prev.map
          : {}),
        [modelId]: { status: "testing" },
      },
    }));

    try {
      const result = await onTestModel(buildTestModelPayloadFromDraft(draft, modelId));
      if (
        !mountedRef.current ||
        probeEpochRef.current !== capturedEpoch ||
        latestKeyConfiguredRef.current !== capturedKeyConfigured ||
        probeSeqRef.current.get(modelId) !== seq
      ) {
        return;
      }
      setProbeBucket((prev) => ({
        epoch: capturedEpoch,
        keyConfigured: capturedKeyConfigured,
        map: {
          ...(prev.epoch === capturedEpoch && prev.keyConfigured === capturedKeyConfigured
            ? prev.map
            : {}),
          [modelId]: { status: "ok", latencyMs: result.latencyMs },
        },
      }));
    } catch (error) {
      if (
        !mountedRef.current ||
        probeEpochRef.current !== capturedEpoch ||
        latestKeyConfiguredRef.current !== capturedKeyConfigured ||
        probeSeqRef.current.get(modelId) !== seq
      ) {
        return;
      }
      setProbeBucket((prev) => ({
        epoch: capturedEpoch,
        keyConfigured: capturedKeyConfigured,
        map: {
          ...(prev.epoch === capturedEpoch && prev.keyConfigured === capturedKeyConfigured
            ? prev.map
            : {}),
          [modelId]: { status: "error", message: normalizeIpcError(error).message },
        },
      }));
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

    setSaving(true);
    setDialogError(null);
    setDialogFeedback(null);

    try {
      const payload = buildSaveProfilePayload(draft, {
        activate: activateAfterSave || draft.isNew || draft.id === activeProfileId,
        maxOutputTokens,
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
              <Button
                variant="outline"
                className="h-8 px-3"
                disabled={editorBusy}
                onClick={handleClose}
              >
                取消
              </Button>
              <Button
                type="submit"
                variant="ink"
                className="h-8 px-4"
                disabled={!configReady || editorBusy}
              >
                {saving ? "保存中..." : "保存配置"}
              </Button>
            </div>
          </div>
        </div>
      }
    >
      <div className="space-y-4">
        <SettingsGroup title="连接与凭据">
          {draft.isNew ? (
            <SettingsRow
              label="服务商"
              icon={<ProviderIcon preset={draft.preset} size={16} />}
              control={(ids) => (
                <Select
                  {...ids}
                  value={draft.preset}
                  options={presetOptions}
                  disabled={!configReady || editorBusy}
                  onValueChange={(nextPreset) => {
                    invalidateDialogProbes();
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
                />
              )}
            />
          ) : (
            <SettingsRow
              kind="action"
              label="服务商"
              icon={<ProviderIcon preset={draft.preset} size={16} />}
              control={() => (
                <span className="text-ui text-fg-secondary">{providerDisplayName}</span>
              )}
            />
          )}

          <SettingsRow
            label="配置名称"
            control={(ids) => (
              <input
                {...ids}
                type="text"
                value={draft.name}
                disabled={!configReady || editorBusy}
                onChange={(event) => {
                  const value = event.target.value;
                  setDraft((prev) => ({ ...prev, name: value }));
                  setDialogFeedback(null);
                }}
                placeholder="例如：Anthropic 官方"
                className={PROVIDER_FIELD_CLASS}
              />
            )}
          />

          {isCustom && (
            <>
              <SettingsRow
                label="接口类型"
                control={(ids) => (
                  <Select
                    {...ids}
                    value={draft.protocol}
                    options={PROTOCOL_OPTIONS}
                    disabled={!configReady || editorBusy}
                    onValueChange={(nextProtocol) => {
                      invalidateDialogProbes();
                      setDraft((prev) => applyProtocolChangeToDraft(prev, nextProtocol));
                      setDialogError(null);
                      setDialogFeedback(null);
                    }}
                  />
                )}
              />

              <SettingsRow
                label="Base URL"
                control={(ids) => (
                  <input
                    {...ids}
                    type="text"
                    value={draft.baseUrl}
                    disabled={!configReady || editorBusy}
                    onChange={(event) => {
                      const value = event.target.value;
                      invalidateDialogProbes();
                      setDraft((prev) => ({ ...prev, baseUrl: value }));
                      setDialogError(null);
                      setDialogFeedback(null);
                    }}
                    placeholder="https://api.example.com"
                    className={PROVIDER_FIELD_CLASS}
                  />
                )}
              />
            </>
          )}

          <SettingsRow
            label="API 密钥"
            {...(needsKeyUpdateForOriginChange
              ? { description: ORIGIN_CHANGE_KEY_REQUIRED_MESSAGE }
              : {})}
            control={(ids) =>
              !draft.isNew && effectiveKeyConfigured ? (
                <div className="flex w-60 max-w-full items-center gap-1.5">
                  <input
                    {...ids}
                    type="password"
                    autoComplete="off"
                    value={draft.apiKeyInput}
                    disabled={!configReady || editorBusy}
                    onChange={(event) => {
                      const value = event.target.value;
                      invalidateDialogProbes();
                      setDraft((prev) => ({ ...prev, apiKeyInput: value }));
                      setDialogError(null);
                      setDialogFeedback(null);
                    }}
                    placeholder="已配置，留空保持不变"
                    className={PROVIDER_INLINE_FIELD_CLASS}
                  />
                  <Button
                    variant="outline"
                    className="h-8 shrink-0 px-2.5"
                    disabled={!configReady || editorBusy}
                    onClick={() => void handleClearApiKey()}
                  >
                    {clearingKey ? "清除中..." : "清除"}
                  </Button>
                </div>
              ) : (
                <input
                  {...ids}
                  type="password"
                  autoComplete="off"
                  value={draft.apiKeyInput}
                  disabled={!configReady || editorBusy}
                  onChange={(event) => {
                    const value = event.target.value;
                    invalidateDialogProbes();
                    setDraft((prev) => ({ ...prev, apiKeyInput: value }));
                    setDialogError(null);
                    setDialogFeedback(null);
                  }}
                  placeholder="输入 API 密钥"
                  className={PROVIDER_FIELD_CLASS}
                />
              )
            }
          />
        </SettingsGroup>

        <ProviderModelsGroup
          draft={draft}
          configReady={configReady}
          editorBusy={editorBusy}
          syncing={syncing}
          probeStates={activeProbeMap}
          canTestModel={canTestDraftModel}
          onSyncModels={() => void handleSyncModels()}
          onAddManualModel={(modelId) => {
            setDraft((prev) => addManualModelToDraft(prev, modelId));
            setDialogFeedback(null);
          }}
          onRemoveModel={(modelId) => {
            setDraft((prev) => removeModelFromDraft(prev, modelId));
          }}
          onSelectPreferredModel={(modelId) => {
            setDraft((prev) => ({ ...prev, preferredModel: modelId }));
          }}
          {...(onTestModel
            ? {
                onTestModel: (modelId: string) => void handleTestDraftModel(modelId),
              }
            : {})}
        />

        {advancedVisibility.hasAny && (
          <SettingsGroup title="高级">
            <button
              type="button"
              aria-expanded={advancedOpen}
              aria-controls={advancedPanelId}
              onClick={() => setAdvancedOpen((prev) => !prev)}
              className="flex min-h-11 w-full items-center justify-between gap-3 px-4 py-2.5 text-left text-ui text-fg transition-colors duration-140 ease-apple first:rounded-t-md last:rounded-b-md hover:bg-fill-hover focus-visible:ring-2 focus-visible:ring-accent focus-visible:outline-none"
            >
              <span className="flex items-center gap-2 font-medium">
                <ChevronRight
                  size={14}
                  strokeWidth={1.6}
                  aria-hidden
                  className={`text-fg-secondary transition-transform duration-180 ease-apple ${
                    advancedOpen ? "rotate-90" : ""
                  }`}
                />
                <span>高级选项</span>
              </span>
              <span className="text-meta text-fg-secondary">{advancedSummary}</span>
            </button>

            {advancedOpen && (
              <div ref={advancedPanelRef} id={advancedPanelId} className="divide-y divide-hairline">
                {advancedVisibility.showAuthMode && (
                  <SettingsRow
                    label="认证模式"
                    control={(ids) => (
                      <Select
                        {...ids}
                        value={draft.authMode}
                        options={AUTH_MODE_OPTIONS}
                        disabled={!configReady || editorBusy}
                        onValueChange={(value) => {
                          invalidateDialogProbes();
                          setDraft((prev) => ({ ...prev, authMode: value }));
                          setDialogFeedback(null);
                        }}
                      />
                    )}
                  />
                )}

                {advancedVisibility.showMaxOutputTokens && (
                  <SettingsRow
                    label="最大输出 Token"
                    control={(ids) => (
                      <input
                        {...ids}
                        type="text"
                        inputMode="numeric"
                        value={draft.maxOutputTokensInput}
                        disabled={!configReady || editorBusy}
                        onChange={(event) => {
                          const value = event.target.value;
                          setDraft((prev) => ({ ...prev, maxOutputTokensInput: value }));
                          setDialogError(null);
                          setDialogFeedback(null);
                        }}
                        placeholder="1–1000000，留空默认"
                        className={PROVIDER_FIELD_CLASS}
                      />
                    )}
                  />
                )}

                {advancedVisibility.showIncludeUsage && (
                  <SettingsRow
                    label="流式用量统计"
                    control={(ids) => (
                      <button
                        {...ids}
                        type="button"
                        role="switch"
                        aria-checked={draft.includeUsage}
                        disabled={!configReady || editorBusy}
                        onClick={() => {
                          setDraft((prev) => ({ ...prev, includeUsage: !prev.includeUsage }));
                          setDialogFeedback(null);
                        }}
                        className="inline-flex h-8 items-center gap-2 rounded-sm px-1 text-ui text-fg transition-colors duration-140 ease-apple focus-visible:ring-2 focus-visible:ring-accent focus-visible:outline-none disabled:pointer-events-none disabled:opacity-50"
                      >
                        <span
                          aria-hidden
                          className={cn(
                            "inline-flex h-5 w-9 shrink-0 items-center rounded-full border p-0.5 transition-colors duration-140 ease-apple",
                            draft.includeUsage
                              ? "border-accent bg-accent"
                              : "border-border-strong bg-fill-selected",
                          )}
                        >
                          <span
                            className={cn(
                              "size-3.5 rounded-full transition-transform duration-140 ease-apple",
                              draft.includeUsage
                                ? "translate-x-4 bg-on-accent"
                                : "translate-x-0 bg-fg-secondary",
                            )}
                          />
                        </span>
                      </button>
                    )}
                  />
                )}
              </div>
            )}
          </SettingsGroup>
        )}
      </div>
    </Dialog>
  );
}
