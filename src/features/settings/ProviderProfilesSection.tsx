import { Pencil, Plus, Trash2 } from "lucide-react";
import { useEffect, useRef, useState } from "react";

import { Button } from "@/lib/ui/button";
import { SettingsGroup, SettingsRow } from "@/lib/ui/settings-group";
import { normalizeIpcError } from "@/services/chat";
import type { IpcError } from "@/types/ipc-common";
import type {
  ProviderProfileDto,
  RuntimeStatusDto,
  SaveProviderProfileInput,
  SyncProviderModelsInput,
  SyncProviderModelsResult,
} from "@/types/ipc-provider";

import {
  combineModels,
  createDraftFromProfile,
  createNewDraft,
  formatProfileSummary,
  type ProfileDraft,
  type RefreshProviderModelsOutcome,
} from "./provider-profile-draft";
import { ProviderDeleteDialog } from "./ProviderDeleteDialog";
import { ProviderProfileDialog, type ProviderProfileSavedEvent } from "./ProviderProfileDialog";
import {
  matchSettingsQuery,
  profileMatchesQuery,
  PROVIDERS_SECTION_KEYWORDS,
  tokenizeQuery,
} from "./settings-index";

export interface ProviderProfilesSectionProps {
  isDesktop: boolean;
  runtimeStatus: RuntimeStatusDto | null;
  runtimeLoading: boolean;
  runtimeError: IpcError | null;
  searchQuery?: string;
  onSaveProfile: (input: SaveProviderProfileInput) => Promise<RuntimeStatusDto>;
  onDeleteProfile: (profileId: string) => Promise<void>;
  onSyncModels: (input: SyncProviderModelsInput) => Promise<SyncProviderModelsResult>;
  onRefreshModels: (profileId: string) => Promise<RefreshProviderModelsOutcome>;
  onSelectActiveModel: (profileId: string, model: string) => Promise<void>;
}

export function ProviderProfilesSection({
  isDesktop,
  runtimeStatus,
  runtimeLoading,
  runtimeError,
  searchQuery = "",
  onSaveProfile,
  onDeleteProfile,
  onSyncModels,
  onRefreshModels,
  onSelectActiveModel,
}: ProviderProfilesSectionProps) {
  const [editorInitialDraft, setEditorInitialDraft] = useState<ProfileDraft | null>(null);
  const [deleteTarget, setDeleteTarget] = useState<ProviderProfileDto | null>(null);
  const [switchingKey, setSwitchingKey] = useState<string | null>(null);
  const [pageError, setPageError] = useState<IpcError | null>(null);
  const [pageFeedback, setPageFeedback] = useState<string | null>(null);
  const mountedRef = useRef(true);

  useEffect(() => {
    mountedRef.current = true;
    return () => {
      mountedRef.current = false;
    };
  }, []);

  const configReady = isDesktop && runtimeStatus !== null;
  const profiles = runtimeStatus?.profiles ?? [];
  const providerPresets = runtimeStatus?.providerPresets ?? [];
  const activeProfileId = runtimeStatus?.activeProfileId ?? null;
  const activeModel = runtimeStatus?.activeModel ?? null;
  const listBusy = switchingKey !== null;
  const interactionLocked = listBusy || editorInitialDraft !== null || deleteTarget !== null;

  const liveEditingProfile =
    editorInitialDraft && !editorInitialDraft.isNew
      ? (profiles.find((p) => p.id === editorInitialDraft.id) ?? null)
      : null;

  function openNewEditor() {
    if (!configReady || interactionLocked) return;
    setPageError(null);
    setPageFeedback(null);
    setEditorInitialDraft(
      createNewDraft(
        providerPresets,
        profiles.map((p) => p.id),
        profiles.map((p) => p.name),
      ),
    );
  }

  function openEditEditor(profile: ProviderProfileDto) {
    if (!configReady || interactionLocked) return;
    setPageError(null);
    setPageFeedback(null);
    setEditorInitialDraft(createDraftFromProfile(profile, activeProfileId, activeModel));
  }

  function openDeleteDialog(profile: ProviderProfileDto) {
    if (!configReady || interactionLocked) return;
    setPageError(null);
    setPageFeedback(null);
    setDeleteTarget(profile);
  }

  async function handleProfileSaved(result: ProviderProfileSavedEvent) {
    setEditorInitialDraft(null);
    setPageError(null);
    if (!result.shouldRefresh) {
      setPageFeedback("连接配置已保存");
      return;
    }

    setPageFeedback("连接配置已保存，正在同步模型…");
    try {
      const outcome = await onRefreshModels(result.profileId);
      if (!mountedRef.current || outcome.status === "stale") return;
      if (outcome.status === "updated") {
        const refreshedProfile = outcome.runtimeStatus.profiles.find(
          (p) => p.id === result.profileId,
        );
        const syncedCount = refreshedProfile?.syncedModels.length ?? 0;
        setPageError(null);
        setPageFeedback(`连接配置已保存，已同步 ${syncedCount} 个模型`);
        return;
      }
      setPageFeedback(null);
      setPageError({
        ...outcome.error,
        message: `连接配置已保存，但模型同步失败：${outcome.error.message}。可编辑该配置重试同步或手动添加模型`,
      });
    } catch (error) {
      if (!mountedRef.current) return;
      const normalized = normalizeIpcError(error);
      setPageFeedback(null);
      setPageError({
        ...normalized,
        message: `连接配置已保存，但模型同步失败：${normalized.message}。可编辑该配置重试同步或手动添加模型`,
      });
    }
  }

  async function handleQuickActivate(profile: ProviderProfileDto) {
    if (!configReady || interactionLocked) return;
    const firstModel = profile.syncedModels[0] ?? profile.customModels[0];
    if (!firstModel) return;
    const key = `${profile.id}:${firstModel}`;
    setSwitchingKey(key);
    setPageError(null);
    setPageFeedback(null);
    try {
      await onSelectActiveModel(profile.id, firstModel);
      if (!mountedRef.current) return;
      setPageFeedback(`已切换为「${profile.name} · ${firstModel}」`);
    } catch (error) {
      if (!mountedRef.current) return;
      setPageError(normalizeIpcError(error));
    } finally {
      if (mountedRef.current) {
        setSwitchingKey(null);
      }
    }
  }

  const listStatusNote = !isDesktop
    ? "浏览器预览模式未连接系统钥匙串，不可新增、同步或保存连接配置"
    : runtimeError && runtimeStatus === null
      ? null
      : runtimeLoading || runtimeStatus === null
        ? "正在读取连接配置与系统钥匙串状态"
        : null;

  const isSearching = tokenizeQuery(searchQuery).length > 0;
  const matchesSectionOverview =
    !isSearching || matchSettingsQuery(searchQuery, PROVIDERS_SECTION_KEYWORDS);
  const visibleProfiles = matchesSectionOverview
    ? profiles
    : profiles.filter((profile) => profileMatchesQuery(profile, searchQuery));

  return (
    <div className="space-y-4">
      <SettingsGroup title="模型与连接配置">
        {listStatusNote && (
          <div className="px-4 py-3 text-ui text-fg-secondary" role="status">
            {listStatusNote}
          </div>
        )}

        {configReady && profiles.length === 0 && (
          <div className="px-4 py-3 text-ui text-fg-secondary">
            暂无已保存的连接配置，点击下方按钮选择服务商预设或新增自定义连接配置。
          </div>
        )}

        {visibleProfiles.map((profile) => {
          const isCurrent = profile.id === activeProfileId;
          const totalModels = combineModels(profile.syncedModels, profile.customModels).length;

          return (
            <SettingsRow
              key={profile.id}
              kind="action"
              label={profile.name}
              description={formatProfileSummary(profile, activeProfileId, activeModel)}
              control={(ids) => (
                <div className="flex shrink-0 items-center gap-1">
                  {!isCurrent && totalModels > 0 && (
                    <Button
                      variant="plain"
                      className="h-7 px-2"
                      disabled={!configReady || listBusy}
                      onClick={() => void handleQuickActivate(profile)}
                    >
                      启用
                    </Button>
                  )}
                  <Button
                    {...ids}
                    variant="plain"
                    aria-label={`编辑 ${profile.name}`}
                    title="编辑配置"
                    className="size-7"
                    disabled={!configReady || listBusy}
                    onClick={() => openEditEditor(profile)}
                  >
                    <Pencil size={14} strokeWidth={1.6} aria-hidden />
                  </Button>
                  <Button
                    variant="plain"
                    aria-label={`删除连接配置 ${profile.name}`}
                    title="删除配置"
                    className="size-7 text-fg-secondary hover:text-danger"
                    disabled={!configReady || listBusy}
                    onClick={() => openDeleteDialog(profile)}
                  >
                    <Trash2 size={14} strokeWidth={1.6} aria-hidden />
                  </Button>
                </div>
              )}
            />
          );
        })}

        {matchesSectionOverview && (
          <SettingsRow
            kind="action"
            label="新增连接配置"
            description="可按服务商预设快速添加，或自定义网关地址与独立钥匙串密钥"
            control={(ids) => (
              <Button
                {...ids}
                variant="outline"
                className="h-8 gap-1.5 px-3"
                disabled={!configReady || listBusy}
                onClick={openNewEditor}
              >
                <Plus size={14} strokeWidth={1.6} aria-hidden />
                <span>新增配置</span>
              </Button>
            )}
          />
        )}
      </SettingsGroup>

      {isDesktop && runtimeError && runtimeStatus === null && (
        <div role="alert" className="rounded-sm bg-danger-soft px-3 py-2 text-ui text-danger">
          无法读取运行时配置：{runtimeError.message}
        </div>
      )}

      {pageError && (
        <div role="alert" className="rounded-sm bg-danger-soft px-3 py-2 text-ui text-danger">
          {pageError.message}
        </div>
      )}

      {pageFeedback && (
        <p role="status" className="px-1 text-ui text-fg-secondary">
          {pageFeedback}
        </p>
      )}

      {editorInitialDraft && (
        <ProviderProfileDialog
          key={`${editorInitialDraft.isNew ? "new" : "edit"}:${editorInitialDraft.id}`}
          initialDraft={editorInitialDraft}
          providerPresets={providerPresets}
          existingProfileIds={profiles.map((p) => p.id)}
          existingProfileNames={profiles.map((p) => p.name)}
          liveProfile={liveEditingProfile}
          activeProfileId={activeProfileId}
          activeModel={activeModel}
          configReady={configReady}
          onClose={() => setEditorInitialDraft(null)}
          onSaved={(result) => void handleProfileSaved(result)}
          onSaveProfile={onSaveProfile}
          onSyncModels={onSyncModels}
        />
      )}

      {deleteTarget && (
        <ProviderDeleteDialog
          key={deleteTarget.id}
          target={deleteTarget}
          isActiveProfile={deleteTarget.id === activeProfileId}
          configReady={configReady}
          onClose={() => setDeleteTarget(null)}
          onDeleted={(deletedId) => {
            if (editorInitialDraft?.id === deletedId) {
              setEditorInitialDraft(null);
            }
            setDeleteTarget(null);
            setPageError(null);
            setPageFeedback("已删除连接配置并清理系统钥匙串密钥");
          }}
          onDeleteProfile={onDeleteProfile}
        />
      )}
    </div>
  );
}
