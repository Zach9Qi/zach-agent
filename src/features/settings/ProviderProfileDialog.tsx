import { useState, type FormEvent } from "react";

import { Button } from "@/lib/ui/button";
import { Dialog } from "@/lib/ui/dialog";
import { Select } from "@/lib/ui/select";
import { SettingsGroup, SettingsRow } from "@/lib/ui/settings-group";
import { normalizeIpcError } from "@/services/chat";
import type { IpcError } from "@/types/ipc-common";
import type {
  ProviderProfileDto,
  SaveProviderProfileInput,
  SyncProviderModelsInput,
  SyncProviderModelsResult,
} from "@/types/ipc-provider";

import {
  addManualModelToDraft,
  applyProtocolChangeToDraft,
  applySyncedModelsToDraft,
  AUTH_MODE_OPTIONS,
  buildSaveProfilePayload,
  createDraftFromProfile,
  INCLUDE_USAGE_OPTIONS,
  MAX_TOKENS_OPTIONS,
  parseMaxOutputTokensInput,
  PROTOCOL_DEFAULT_BASE_URL,
  PROTOCOL_OPTIONS,
  PROVIDER_FIELD_CLASS,
  removeModelFromDraft,
  SYSTEM_ROLE_OPTIONS,
  type ProfileDraft,
} from "./provider-profile-draft";
import { ProviderModelsGroup } from "./ProviderModelsGroup";

export interface ProviderProfileDialogProps {
  initialDraft: ProfileDraft;
  liveProfile: ProviderProfileDto | null;
  activeProfileId: string | null;
  activeModel: string | null;
  configReady: boolean;
  onClose: () => void;
  onSaved: () => void;
  onSaveProfile: (input: SaveProviderProfileInput) => Promise<void>;
  onSyncModels: (input: SyncProviderModelsInput) => Promise<SyncProviderModelsResult>;
}

export function ProviderProfileDialog({
  initialDraft,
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
  const [saving, setSaving] = useState(false);
  const [clearingKey, setClearingKey] = useState(false);
  const [syncing, setSyncing] = useState(false);
  const [dialogError, setDialogError] = useState<IpcError | null>(null);
  const [dialogFeedback, setDialogFeedback] = useState<string | null>(null);

  const editorBusy = saving || clearingKey || syncing;
  // 当后端更新了正在编辑的 Profile（如清除密钥或保存后），同步刷新草稿里的钥匙串状态。
  const effectiveKeyConfigured = liveProfile
    ? liveProfile.apiKeyConfigured
    : draft.savedKeyConfigured;

  function handleClose() {
    if (editorBusy) return;
    onClose();
  }

  async function handleSyncModels() {
    if (!configReady || editorBusy) return;
    setSyncing(true);
    setDialogError(null);
    setDialogFeedback(null);

    const payload: SyncProviderModelsInput = {
      ...(!draft.isNew ? { profileId: draft.id } : {}),
      protocol: draft.protocol,
      baseUrl: draft.baseUrl.trim(),
      ...(draft.protocol === "anthropic_messages"
        ? { anthropic: { authMode: draft.authMode } }
        : {}),
      ...(draft.apiKeyInput !== "" ? { apiKey: draft.apiKeyInput } : {}),
    };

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

    let maxOutputTokens: number | null = null;
    if (draft.protocol === "anthropic_messages") {
      const parsed = parseMaxOutputTokensInput(draft.maxOutputTokensInput);
      if (!parsed.ok) {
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
      });
      await onSaveProfile(payload);
      // 保存成功后由父级卸载本弹窗以彻底销毁临时草稿，绝不在内存中滞留明文密钥。
      onSaved();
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
      description="同一协议可独立维护网关地址、系统钥匙串密钥与可用模型列表"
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
              <Button variant="outline" className="h-8 px-3" disabled={editorBusy} onClick={handleClose}>
                取消
              </Button>
              <Button type="submit" variant="ink" className="h-8 px-4" disabled={!configReady || editorBusy}>
                {saving ? "保存中..." : "保存配置"}
              </Button>
            </div>
          </div>
        </div>
      }
    >
      <div className="space-y-4">
        <SettingsGroup title="连接与凭据">
          <SettingsRow
            label="配置名称"
            description="用于区分同协议的多个网关与账号（如“Anthropic 官方”“公司中转”）"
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

          <SettingsRow
            label="协议类型"
            description="三协议均通过微内核协议无关 IR 调度，跨协议切模型自动安全降级推理块"
            control={(ids) => (
              <Select
                {...ids}
                value={draft.protocol}
                options={PROTOCOL_OPTIONS}
                disabled={!configReady || editorBusy}
                onValueChange={(nextProtocol) => {
                  setDraft((prev) => applyProtocolChangeToDraft(prev, nextProtocol));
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
                  setDialogFeedback(null);
                }}
                placeholder={PROTOCOL_DEFAULT_BASE_URL[draft.protocol]}
                className={PROVIDER_FIELD_CLASS}
              />
            )}
          />

          {draft.protocol === "anthropic_messages" && (
            <>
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
            </>
          )}

          {draft.protocol === "openai_chat_completions" && (
            <>
              <SettingsRow
                label="系统提示词角色"
                description="OpenAI 官方默认使用 developer，部分兼容网关需切为 system"
                control={(ids) => (
                  <Select
                    {...ids}
                    value={draft.systemRole}
                    options={SYSTEM_ROLE_OPTIONS}
                    disabled={!configReady || editorBusy}
                    onValueChange={(value) => {
                      setDraft((prev) => ({ ...prev, systemRole: value }));
                      setDialogFeedback(null);
                    }}
                  />
                )}
              />
              <SettingsRow
                label="输出上限字段"
                description="兼容仅识别 max_tokens 的旧版 OpenAI 网关"
                control={(ids) => (
                  <Select
                    {...ids}
                    value={draft.maxTokensParam}
                    options={MAX_TOKENS_OPTIONS}
                    disabled={!configReady || editorBusy}
                    onValueChange={(value) => {
                      setDraft((prev) => ({ ...prev, maxTokensParam: value }));
                      setDialogFeedback(null);
                    }}
                  />
                )}
              />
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
            </>
          )}

          {draft.protocol === "openai_responses" && (
            <SettingsRow
              kind="action"
              label="会话状态模式"
              description="固定采用无状态 store: false，保证跨配置与跨协议切换历史一致"
              control={() => <span className="text-meta text-fg-secondary">无状态</span>}
            />
          )}

          <SettingsRow
            label="API 密钥"
            description="按配置隔离写入系统钥匙串，留空提交将保留该配置既有密钥"
            control={(ids) => (
              <input
                {...ids}
                type="password"
                autoComplete="off"
                value={draft.apiKeyInput}
                disabled={!configReady || editorBusy}
                onChange={(event) => {
                  const value = event.target.value;
                  setDraft((prev) => ({ ...prev, apiKeyInput: value }));
                  setDialogFeedback(null);
                }}
                placeholder={effectiveKeyConfigured ? "已配置，留空保持不变" : "输入 API 密钥"}
                className={PROVIDER_FIELD_CLASS}
              />
            )}
          />

          <SettingsRow
            kind="action"
            label="钥匙串状态"
            description={
              draft.isNew
                ? "保存配置后密钥将独立存入系统钥匙串"
                : effectiveKeyConfigured
                  ? "已存入系统钥匙串"
                  : "尚未配置密钥"
            }
            control={(ids) => (
              <Button
                {...ids}
                variant="outline"
                className="h-8 px-3"
                disabled={!configReady || editorBusy || draft.isNew || !effectiveKeyConfigured}
                onClick={() => void handleClearApiKey()}
              >
                {clearingKey ? "清除中..." : "清除密钥"}
              </Button>
            )}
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
      </div>
    </Dialog>
  );
}
