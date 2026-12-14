import ChevronRight from "~icons/lucide/chevron-right";
import { useEffect, useId, useRef } from "react";

import { Button } from "@/lib/ui/button";
import { Select, type SelectOption } from "@/lib/ui/select";
import { Switch } from "@/lib/ui/switch";
import { FieldCluster, TextField } from "@/lib/ui/text-field";
import { ProviderIcon } from "@/shared/provider-icon";
import { PROTOCOL_SHORT_LABELS } from "@/shared/provider-models";
import { SettingsGroup, SettingsRow } from "@/shared/settings-group";
import type {
  AuthMode,
  ProtocolKind,
  ProviderPresetDto,
  ProviderPresetId,
} from "@/types/ipc-provider";

import {
  AUTH_MODE_OPTIONS,
  PROTOCOL_OPTIONS,
  type AdvancedFieldsVisibility,
  type ProfileDraft,
} from "./provider-profile-draft";

export interface ProviderConnectionGroupProps {
  draft: ProfileDraft;
  providerPresets: readonly ProviderPresetDto[];
  effectiveKeyConfigured: boolean;
  disabled: boolean;
  clearingKey: boolean;
  onPresetChange: (preset: ProviderPresetId) => void;
  onNameChange: (name: string) => void;
  onProtocolChange: (protocol: ProtocolKind) => void;
  onBaseUrlChange: (baseUrl: string) => void;
  onApiKeyChange: (apiKey: string) => void;
  onClearApiKey: () => void;
}

export function ProviderConnectionGroup({
  draft,
  providerPresets,
  effectiveKeyConfigured,
  disabled,
  clearingKey,
  onPresetChange,
  onNameChange,
  onProtocolChange,
  onBaseUrlChange,
  onApiKeyChange,
  onClearApiKey,
}: ProviderConnectionGroupProps) {
  const isCustom = draft.preset === "custom";
  const presetOptions: SelectOption<ProviderPresetId>[] = [
    ...providerPresets.map((preset) => ({ value: preset.id, label: preset.name })),
    { value: "custom", label: "自定义" },
  ];
  const providerDisplayName = isCustom
    ? "自定义"
    : (providerPresets.find((preset) => preset.id === draft.preset)?.name ??
      PROTOCOL_SHORT_LABELS[draft.protocol]);

  return (
    <SettingsGroup title="连接与凭据">
      {draft.isNew ? (
        <SettingsRow
          label="服务商"
          icon={<ProviderIcon preset={draft.preset} size={16} className="text-fg" />}
          control={(ids) => (
            <Select
              {...ids}
              value={draft.preset}
              options={presetOptions}
              disabled={disabled}
              onValueChange={onPresetChange}
            />
          )}
        />
      ) : (
        <SettingsRow
          kind="action"
          label="服务商"
          icon={<ProviderIcon preset={draft.preset} size={16} className="text-fg" />}
          control={() => <span className="text-ui text-fg-secondary">{providerDisplayName}</span>}
        />
      )}

      <SettingsRow
        label="配置名称"
        control={(ids) => (
          <TextField
            {...ids}
            type="text"
            value={draft.name}
            disabled={disabled}
            onChange={(event) => onNameChange(event.target.value)}
            placeholder="例如：Anthropic 官方"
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
                disabled={disabled}
                onValueChange={onProtocolChange}
              />
            )}
          />

          <SettingsRow
            label="Base URL"
            control={(ids) => (
              <TextField
                {...ids}
                type="text"
                value={draft.baseUrl}
                disabled={disabled}
                onChange={(event) => onBaseUrlChange(event.target.value)}
                placeholder="https://api.example.com"
              />
            )}
          />
        </>
      )}

      <SettingsRow
        label="API 密钥"
        control={(ids) =>
          !draft.isNew && effectiveKeyConfigured ? (
            <FieldCluster>
              <TextField
                {...ids}
                type="password"
                autoComplete="off"
                value={draft.apiKeyInput}
                disabled={disabled}
                onChange={(event) => onApiKeyChange(event.target.value)}
                placeholder="已配置，留空保持不变"
                width="fill"
              />
              <Button
                variant="outline"
                size="md"
                className="shrink-0 px-2.5"
                disabled={disabled}
                onClick={onClearApiKey}
              >
                {clearingKey ? "清除中..." : "清除"}
              </Button>
            </FieldCluster>
          ) : (
            <TextField
              {...ids}
              type="password"
              autoComplete="off"
              value={draft.apiKeyInput}
              disabled={disabled}
              onChange={(event) => onApiKeyChange(event.target.value)}
              placeholder="输入 API 密钥"
            />
          )
        }
      />
    </SettingsGroup>
  );
}

export interface ProviderAdvancedGroupProps {
  draft: ProfileDraft;
  visibility: AdvancedFieldsVisibility;
  open: boolean;
  disabled: boolean;
  onToggleOpen: () => void;
  onAuthModeChange: (authMode: AuthMode) => void;
  onMaxOutputTokensChange: (value: string) => void;
  onIncludeUsageChange: (checked: boolean) => void;
}

export function ProviderAdvancedGroup({
  draft,
  visibility,
  open,
  disabled,
  onToggleOpen,
  onAuthModeChange,
  onMaxOutputTokensChange,
  onIncludeUsageChange,
}: ProviderAdvancedGroupProps) {
  const advancedPanelId = useId();
  const advancedPanelRef = useRef<HTMLDivElement | null>(null);

  useEffect(() => {
    if (!open) return;
    advancedPanelRef.current?.scrollIntoView?.({ block: "nearest" });
  }, [open]);

  if (!visibility.hasAny) {
    return null;
  }

  const advancedSummary =
    visibility.showAuthMode && visibility.showMaxOutputTokens
      ? "认证模式 · 最大输出 Token"
      : visibility.showMaxOutputTokens
        ? "最大输出 Token"
        : visibility.showIncludeUsage
          ? "流式用量统计"
          : "";

  return (
    <SettingsGroup title="高级">
      <button
        type="button"
        aria-expanded={open}
        aria-controls={advancedPanelId}
        onClick={onToggleOpen}
        className="flex min-h-11 w-full items-center justify-between gap-3 px-4 py-2.5 text-left text-ui text-fg transition-colors duration-140 ease-apple first:rounded-t-md last:rounded-b-md hover:bg-fill-hover focus-visible:ring-2 focus-visible:ring-accent focus-visible:outline-none"
      >
        <span className="flex items-center gap-2 font-medium">
          <ChevronRight
            size={14}
            strokeWidth={1.6}
            aria-hidden
            className={`text-fg-secondary transition-transform duration-180 ease-apple ${
              open ? "rotate-90" : ""
            }`}
          />
          <span>高级选项</span>
        </span>
        <span className="text-meta text-fg-secondary">{advancedSummary}</span>
      </button>

      {open && (
        <div ref={advancedPanelRef} id={advancedPanelId} className="divide-y divide-hairline">
          {visibility.showAuthMode && (
            <SettingsRow
              label="认证模式"
              control={(ids) => (
                <Select
                  {...ids}
                  value={draft.authMode}
                  options={AUTH_MODE_OPTIONS}
                  disabled={disabled}
                  onValueChange={onAuthModeChange}
                />
              )}
            />
          )}

          {visibility.showMaxOutputTokens && (
            <SettingsRow
              label="最大输出 Token"
              control={(ids) => (
                <TextField
                  {...ids}
                  type="text"
                  inputMode="numeric"
                  value={draft.maxOutputTokensInput}
                  disabled={disabled}
                  onChange={(event) => onMaxOutputTokensChange(event.target.value)}
                  placeholder="1–1000000，留空默认"
                />
              )}
            />
          )}

          {visibility.showIncludeUsage && (
            <SettingsRow
              label="流式用量统计"
              control={(ids) => (
                <Switch
                  {...ids}
                  checked={draft.includeUsage}
                  disabled={disabled}
                  onCheckedChange={onIncludeUsageChange}
                />
              )}
            />
          )}
        </div>
      )}
    </SettingsGroup>
  );
}
