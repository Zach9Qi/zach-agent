import { useState } from "react";
import Copy from "~icons/lucide/copy";
import FolderOpen from "~icons/lucide/folder-open";
import Pencil from "~icons/lucide/pencil";
import Plus from "~icons/lucide/plus";
import Trash2 from "~icons/lucide/trash-2";

import { Button } from "@/lib/ui/button";
import { Select, type SelectOption } from "@/lib/ui/select";
import { Switch } from "@/lib/ui/switch";
import { SettingsGroup, SettingsRow } from "@/shared/settings-group";
import type {
  PresetAssetDto,
  PromptAssetSaveInput,
  UpdatePromptSettingsInput,
} from "@/types/ipc-prompts";

import { PresetEditDialog, type PresetDialogState } from "./PresetEditDialog";
import { ProfileEditDialog } from "./ProfileEditDialog";
import { PromptAssetDeleteDialog, type PromptAssetDeleteTarget } from "./PromptAssetDeleteDialog";
import { PromptDiagnosticList } from "./PromptDiagnosticList";
import {
  formatPresetSummaryMeta,
  GENERAL_PRESET_VALUE,
  partitionDiagnostics,
} from "./prompt-asset-draft";
import type { PromptAssetsController } from "./use-prompt-assets";

export interface PresetsAndProfileViewProps {
  controller: PromptAssetsController;
}

function buildDefaultPresetOptions(presets: readonly PresetAssetDto[]): SelectOption<string>[] {
  const options: SelectOption<string>[] = [
    { value: GENERAL_PRESET_VALUE, label: "通用（无角色预设）" },
  ];
  for (const preset of presets) {
    if (!preset.enabled) continue;
    options.push({
      value: preset.id,
      label: preset.readonly ? `${preset.name}（内置）` : preset.name,
    });
  }
  return options;
}

function formatProfileDescription(
  enabled: boolean | undefined,
  body: string | undefined,
): string {
  const trimmed = body?.trim() ?? "";
  if (!trimmed) {
    return "尚未编写个人画像内容（profile.md），点击右侧按钮添加长期偏好。";
  }
  const singleLine = trimmed.replace(/\s+/g, " ");
  const preview = singleLine.length > 64 ? `${singleLine.slice(0, 64)}…` : singleLine;
  return `${enabled ? "已启用" : "已停用"} · ${preview}`;
}

/** 设置页「指令与技能 -> 预设与画像」子视图：全局默认预设、外置指令、缓存保留、个人画像与角色预设 CRUD。 */
export function PresetsAndProfileView({ controller }: PresetsAndProfileViewProps) {
  const { snapshot, pending, errors, clearError, updateSettings, saveAsset, deleteAsset, openDir } =
    controller;
  const [profileOpen, setProfileOpen] = useState(false);
  const [presetDialog, setPresetDialog] = useState<PresetDialogState | null>(null);
  const [deleteTarget, setDeleteTarget] = useState<PromptAssetDeleteTarget | null>(null);

  if (!snapshot) {
    return null;
  }

  const { settings, profile, presets, diagnostics } = snapshot;
  const { presetDiagnostics } = partitionDiagnostics(diagnostics);
  const presetOptions = buildDefaultPresetOptions(presets);
  const activePresetIds = new Set(presets.filter((p) => p.enabled).map((p) => p.id));
  const rawDefaultId = settings.defaultPresetId?.trim() || "";
  const hasDanglingDefault = rawDefaultId !== "" && !activePresetIds.has(rawDefaultId);
  const selectedPresetValue = hasDanglingDefault
    ? GENERAL_PRESET_VALUE
    : rawDefaultId || GENERAL_PRESET_VALUE;

  const submitSettingsPatch = (patch: Partial<UpdatePromptSettingsInput>) => {
    void updateSettings({
      defaultPresetId: hasDanglingDefault ? null : (settings.defaultPresetId ?? null),
      externalInstructionsEnabled: settings.externalInstructionsEnabled,
      extendedPromptCacheTtl: settings.extendedPromptCacheTtl,
      ...patch,
    });
  };

  const handleDefaultPresetChange = (nextValue: string) => {
    submitSettingsPatch({
      defaultPresetId: nextValue === GENERAL_PRESET_VALUE ? null : nextValue,
    });
  };

  const handleExternalToggle = (checked: boolean) => {
    submitSettingsPatch({ externalInstructionsEnabled: checked });
  };

  const handleExtendedCacheTtlToggle = (checked: boolean) => {
    submitSettingsPatch({ extendedPromptCacheTtl: checked });
  };

  const handleSaveProfile = (input: { enabled: boolean; body: string }) => {
    return saveAsset({ kind: "profile", enabled: input.enabled, body: input.body });
  };

  const handleSavePreset = (input: PromptAssetSaveInput) => {
    return saveAsset(input);
  };

  const handleConfirmDelete = async () => {
    if (!deleteTarget) return;
    const ok = await deleteAsset({ kind: "preset", id: deleteTarget.id, scope: "global" });
    if (ok) {
      setDeleteTarget(null);
    }
  };

  return (
    <div className="space-y-6">
      <div className="space-y-2">
        <SettingsGroup title="全局设置">
          <SettingsRow
            label="新建会话默认预设"
            description={
              hasDanglingDefault
                ? `原默认预设「${rawDefaultId}」已禁用或不存在，当前将回退为「通用」，请重新选择保存。`
                : "新开对话时自动应用的角色设定；选择「通用」则仅保留核心系统指令。"
            }
            control={(ids) => (
              <Select
                {...ids}
                aria-label="新建会话默认预设"
                value={selectedPresetValue}
                options={presetOptions}
                allowReselect={hasDanglingDefault}
                disabled={pending}
                onValueChange={handleDefaultPresetChange}
              />
            )}
          />
          <SettingsRow
            kind="action"
            label="加载外部项目指令（AGENTS.md）"
            description="仅在受信任的工作区根目录生效，关闭后不读取根目录 AGENTS.md。"
            control={(ids) => (
              <Switch
                {...ids}
                aria-label="加载外部项目指令"
                checked={settings.externalInstructionsEnabled}
                disabled={pending}
                onCheckedChange={handleExternalToggle}
              />
            )}
          />
          <SettingsRow
            kind="action"
            label="延长缓存保留"
            description="仅影响 Anthropic 1h（写价 2x）与 OpenAI 新代付费 12h；OpenAI 免费 24h 模型默认自动开启。"
            control={(ids) => (
              <Switch
                {...ids}
                aria-label="延长缓存保留"
                checked={settings.extendedPromptCacheTtl}
                disabled={pending}
                onCheckedChange={handleExtendedCacheTtlToggle}
              />
            )}
          />
        </SettingsGroup>
        {errors.settings && (
          <div role="alert" className="rounded-sm bg-danger-soft px-3 py-2 text-ui text-danger">
            {errors.settings.message}
          </div>
        )}
      </div>

      <div className="space-y-2">
        <SettingsGroup title="个人画像">
          <SettingsRow
            kind="action"
            label="个人画像（profile.md）"
            description={formatProfileDescription(profile?.enabled, profile?.body)}
            control={() => (
              <Button
                type="button"
                variant="outline"
                size="md"
                onClick={() => {
                  clearError("profile");
                  setProfileOpen(true);
                }}
              >
                <Pencil className="h-3.5 w-3.5" aria-hidden="true" />
                {profile?.body?.trim() ? "编辑画像" : "编写画像"}
              </Button>
            )}
          />
        </SettingsGroup>
        {errors.profile && !profileOpen && (
          <div role="alert" className="rounded-sm bg-danger-soft px-3 py-2 text-ui text-danger">
            {errors.profile.message}
          </div>
        )}
      </div>

      <div className="space-y-2">
        <SettingsGroup
          title="角色预设"
          action={
            <div className="flex items-center gap-2">
              <Button
                type="button"
                variant="plain"
                size="md"
                onClick={() => void openDir("presets")}
              >
                <FolderOpen className="h-3.5 w-3.5" aria-hidden="true" />
                打开目录
              </Button>
              <Button
                type="button"
                variant="outline"
                size="md"
                onClick={() => {
                  clearError("preset");
                  setPresetDialog({ mode: "create" });
                }}
              >
                <Plus className="h-3.5 w-3.5" aria-hidden="true" />
                新建预设
              </Button>
            </div>
          }
        >
          <ul aria-label="角色预设列表" className="divide-y divide-hairline">
            {presets.map((preset) => {
              const isDefault = settings.defaultPresetId === preset.id;
              const metaSummary = formatPresetSummaryMeta(preset);
              return (
                <li
                  key={`${preset.scope}-${preset.id}`}
                  className="flex items-start justify-between gap-4 px-4 py-3"
                >
                  <div className="min-w-0 flex-1 space-y-1">
                    <div className="flex flex-wrap items-center gap-2">
                      <span className="text-ui font-medium text-fg">{preset.name}</span>
                      <code className="font-mono text-meta text-fg-secondary">{preset.id}</code>
                      {isDefault && (
                        <span className="rounded-sm border border-accent-border bg-accent-tint px-1.5 py-0.5 text-meta font-medium text-accent">
                          当前默认
                        </span>
                      )}
                      {preset.readonly && (
                        <span className="rounded-sm border border-hairline bg-surface-subtle px-1.5 py-0.5 text-meta text-fg-secondary">
                          内置只读
                        </span>
                      )}
                      {!preset.enabled && (
                        <span className="rounded-sm border border-hairline bg-surface-subtle px-1.5 py-0.5 text-meta text-fg-secondary">
                          已禁用
                        </span>
                      )}
                    </div>
                    <p className="text-meta text-fg-secondary">
                      {preset.description || "暂无预设说明"}
                    </p>
                    {metaSummary && <p className="text-meta text-fg-secondary">{metaSummary}</p>}
                  </div>

                  <div className="flex shrink-0 items-center gap-1.5">
                    {preset.readonly ? (
                      <Button
                        type="button"
                        variant="outline"
                        size="sm"
                        onClick={() => {
                          clearError("preset");
                          setPresetDialog({ mode: "duplicate", source: preset });
                        }}
                      >
                        <Copy className="h-3.5 w-3.5" aria-hidden="true" />
                        复制为自定义预设
                      </Button>
                    ) : (
                      <>
                        <Button
                          type="button"
                          variant="outline"
                          size="sm"
                          onClick={() => {
                            clearError("preset");
                            setPresetDialog({ mode: "edit", preset });
                          }}
                        >
                          编辑
                        </Button>
                        <Button
                          type="button"
                          variant="plain"
                          size="sm"
                          aria-label={`复制预设 ${preset.name}`}
                          onClick={() => {
                            clearError("preset");
                            setPresetDialog({ mode: "duplicate", source: preset });
                          }}
                        >
                          <Copy className="h-3.5 w-3.5" aria-hidden="true" />
                          复制
                        </Button>
                        <Button
                          type="button"
                          variant="plain"
                          size="icon-md"
                          aria-label={`删除预设 ${preset.name}`}
                          onClick={() => {
                            clearError("preset");
                            setDeleteTarget({
                              kind: "preset",
                              id: preset.id,
                              label: preset.name,
                            });
                          }}
                        >
                          <Trash2 className="h-3.5 w-3.5 text-fg-tertiary" aria-hidden="true" />
                        </Button>
                      </>
                    )}
                  </div>
                </li>
              );
            })}
          </ul>
        </SettingsGroup>
        {errors.dir && (
          <div role="alert" className="rounded-sm bg-danger-soft px-3 py-2 text-ui text-danger">
            {errors.dir.message}
          </div>
        )}
        {errors.preset && !presetDialog && !deleteTarget && (
          <div role="alert" className="rounded-sm bg-danger-soft px-3 py-2 text-ui text-danger">
            {errors.preset.message}
          </div>
        )}
      </div>

      <PromptDiagnosticList diagnostics={presetDiagnostics} ariaLabel="预设与画像诊断提示" />

      <ProfileEditDialog
        open={profileOpen}
        profile={profile}
        pending={pending}
        error={errors.profile}
        onClose={() => {
          clearError("profile");
          setProfileOpen(false);
        }}
        onSave={handleSaveProfile}
      />

      <PresetEditDialog
        state={presetDialog}
        presets={presets}
        pending={pending}
        error={errors.preset}
        onClose={() => {
          clearError("preset");
          setPresetDialog(null);
        }}
        onSave={handleSavePreset}
      />

      <PromptAssetDeleteDialog
        target={deleteTarget}
        pending={pending}
        errorMessage={errors.preset?.message ?? null}
        onClose={() => {
          clearError("preset");
          setDeleteTarget(null);
        }}
        onConfirm={handleConfirmDelete}
      />
    </div>
  );
}
