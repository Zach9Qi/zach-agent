import { ChevronRight } from "lucide-react";
import { useEffect, useId, useRef, useState, type FormEvent } from "react";

import { Button } from "@/lib/ui/button";
import { Dialog } from "@/lib/ui/dialog";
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
} from "@/types/ipc-provider";

import {
  addManualModelToDraft,
  applyPresetChangeToDraft,
  applyProtocolChangeToDraft,
  applySyncedModelsToDraft,
  AUTH_MODE_OPTIONS,
  buildSaveProfilePayload,
  buildSyncModelsPayload,
  createDraftFromProfile,
  getAdvancedFieldsVisibility,
  hasCustomOriginChanged,
  INCLUDE_USAGE_OPTIONS,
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
}: ProviderProfileDialogProps) {
  const [draft, setDraft] = useState<ProfileDraft>(initialDraft);
  const [advancedOpen, setAdvancedOpen] = useState(false);
  const [saving, setSaving] = useState(false);
  const [clearingKey, setClearingKey] = useState(false);
  const [syncing, setSyncing] = useState(false);
  const [dialogError, setDialogError] = useState<IpcError | null>(null);
  const [dialogFeedback, setDialogFeedback] = useState<string | null>(null);
  const advancedPanelId = useId();
  const advancedPanelRef = useRef<HTMLDivElement | null>(null);

  useEffect(() => {
    if (!advancedOpen) return;
    advancedPanelRef.current?.scrollIntoView?.({ block: "nearest" });
  }, [advancedOpen]);

  const editorBusy = saving || clearingKey || syncing;
  const isCustom = draft.preset === "custom";
  // 以草稿状态为主并同步外部 liveProfile 的清除结果，确保弹窗内清除密钥后即时反映占位与按钮隐藏。
  const effectiveKeyConfigured =
    draft.savedKeyConfigured && (liveProfile ? liveProfile.apiKeyConfigured : true);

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
      setDraft((prev) => applySyncedModelsToDraft(prev, result.models));
      setDialogFeedback(`已同步 ${result.models.length} 个可用模型（自定义模型已保留）`);
    } catch (error) {
      setDialogError(normalizeIpcError(error));
    } finally {
      setSyncing(false);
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
      setDraft((prev) => ({ ...prev, apiKeyInput: "", savedKeyConfigured: false }));
      setDialogError(null);
      setDialogFeedback("已清除该配置在系统钥匙串中的密钥");
    } catch (error) {
      setDialogError(normalizeIpcError(error));
    } finally {
      setClearingKey(false);
    }
  }

  return (
    <Dialog
      open
      size="lg"
      title={draft.isNew ? "新增连接配置" : `编辑连接配置：${draft.name || draft.id}`}
      description="选择服务商预设或自定义网关，密钥按配置独立存入系统钥匙串"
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
              description="选择内置服务商预设，或切至自定义填写私有网关"
              control={(ids) => (
                <Select
                  {...ids}
                  value={draft.preset}
                  options={presetOptions}
                  disabled={!configReady || editorBusy}
                  onValueChange={(nextPreset) => {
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
              description="已保存配置不可切换服务商，如需更换请新建配置"
              control={() => (
                <span className="text-ui text-fg-secondary">{providerDisplayName}</span>
              )}
            />
          )}

          <SettingsRow
            label="配置名称"
            description="用于区分同服务商的多个账号或网关"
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
                description="选择自定义网关兼容的上游协议接口"
                control={(ids) => (
                  <Select
                    {...ids}
                    value={draft.protocol}
                    options={PROTOCOL_OPTIONS}
                    disabled={!configReady || editorBusy}
                    onValueChange={(nextProtocol) => {
                      setDraft((prev) => applyProtocolChangeToDraft(prev, nextProtocol));
                      setDialogError(null);
                      setDialogFeedback(null);
                    }}
                  />
                )}
              />

              <SettingsRow
                label="Base URL"
                description="仅允许 http 或 https 网关根地址，不支持内嵌凭据或查询参数"
                control={(ids) => (
                  <input
                    {...ids}
                    type="text"
                    value={draft.baseUrl}
                    disabled={!configReady || editorBusy}
                    onChange={(event) => {
                      const value = event.target.value;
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
            description={
              needsKeyUpdateForOriginChange
                ? ORIGIN_CHANGE_KEY_REQUIRED_MESSAGE
                : "按配置隔离写入系统钥匙串，留空保持既有密钥"
            }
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
                    description="选择 Anthropic 上游 API 密钥请求头格式"
                    control={(ids) => (
                      <Select
                        {...ids}
                        value={draft.authMode}
                        options={AUTH_MODE_OPTIONS}
                        disabled={!configReady || editorBusy}
                        onValueChange={(value) => {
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
                    description="可选（1–1000000）；留空按推理强度自动选择默认上限"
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
                        placeholder="留空使用默认"
                        className={PROVIDER_FIELD_CLASS}
                      />
                    )}
                  />
                )}

                {advancedVisibility.showIncludeUsage && (
                  <SettingsRow
                    label="流式用量统计"
                    description="在流式请求中附带 stream_options.include_usage"
                    control={(ids) => (
                      <Select
                        {...ids}
                        value={draft.includeUsage ? "on" : "off"}
                        options={INCLUDE_USAGE_OPTIONS}
                        disabled={!configReady || editorBusy}
                        onValueChange={(value) => {
                          const includeUsage = value === "on";
                          setDraft((prev) => ({ ...prev, includeUsage }));
                          setDialogFeedback(null);
                        }}
                      />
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
