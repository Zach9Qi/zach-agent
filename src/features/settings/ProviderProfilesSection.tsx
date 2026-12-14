import Plus from "~icons/lucide/plus";
import { useEffect, useRef, useState } from "react";

import { matchesQuery, tokenizeQuery } from "@/lib/search-query";
import { Button } from "@/lib/ui/button";
import { ProviderIcon, ProviderIconTile } from "@/shared/provider-icon";
import { normalizeIpcError } from "@/services/chat";
import type { IpcError } from "@/types/ipc-common";
import type {
  ProviderPresetId,
  ProviderProfileDto,
  ReasoningEffort,
  RuntimeStatusDto,
  SaveProviderProfileInput,
  SetDefaultModelPolicyInput,
  SyncProviderModelsInput,
  SyncProviderModelsResult,
  TestProviderModelInput,
  TestProviderModelResult,
} from "@/types/ipc-provider";

import { DefaultModelAndReasoningGroup } from "./DefaultModelAndReasoningGroup";
import { ModelTestSection } from "./ModelTestSection";
import {
  createDraftFromProfile,
  createNewDraft,
  type ProfileDraft,
  type RefreshProviderModelsOutcome,
} from "./provider-profile-draft";
import { ProviderDeleteDialog } from "./ProviderDeleteDialog";
import { ProviderPlazaCard } from "./ProviderPlazaCard";
import { ProviderProfileDialog, type ProviderProfileSavedEvent } from "./ProviderProfileDialog";
import { profileMatchesQuery, PROVIDERS_SECTION_KEYWORDS } from "./settings-index";
import { useModelProbes } from "./use-model-probes";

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
  onTestModel?: (input: TestProviderModelInput) => Promise<TestProviderModelResult>;
  onSetDefaultModelPolicy: (
    input: SetDefaultModelPolicyInput,
  ) => Promise<RuntimeStatusDto | undefined>;
  onSetDefaultReasoningEffort: (
    effort: ReasoningEffort | null,
  ) => Promise<RuntimeStatusDto | undefined>;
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
  onTestModel,
  onSetDefaultModelPolicy,
  onSetDefaultReasoningEffort,
}: ProviderProfilesSectionProps) {
  const [editorInitialDraft, setEditorInitialDraft] = useState<ProfileDraft | null>(null);
  const [deleteTarget, setDeleteTarget] = useState<ProviderProfileDto | null>(null);
  const [refreshingIds, setRefreshingIds] = useState<Record<string, boolean>>({});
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
  const interactionLocked = editorInitialDraft !== null || deleteTarget !== null;

  const {
    probeMap,
    batchRunning,
    invalidateProfileProbes,
    testSingleModel,
    testBatchModels,
    stopBatchTest,
    clearProbeResults,
  } = useModelProbes({
    configReady,
    ...(onTestModel ? { onTestModel } : {}),
  });

  const liveEditingProfile =
    editorInitialDraft && !editorInitialDraft.isNew
      ? (profiles.find((p) => p.id === editorInitialDraft.id) ?? null)
      : null;

  function openNewEditor(preferredPreset?: ProviderPresetId) {
    if (!configReady || interactionLocked) return;
    setPageError(null);
    setPageFeedback(null);
    setEditorInitialDraft(
      createNewDraft(
        providerPresets,
        profiles.map((p) => p.id),
        profiles.map((p) => p.name),
        preferredPreset,
      ),
    );
  }

  function openEditEditor(profile: ProviderProfileDto) {
    if (!configReady || interactionLocked) return;
    setPageError(null);
    setPageFeedback(null);
    setEditorInitialDraft(createDraftFromProfile(profile));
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
    invalidateProfileProbes(result.profileId);

    if (!result.shouldRefresh) {
      setPageFeedback("配置已保存");
      return;
    }

    setPageFeedback("配置已保存，正在同步模型…");
    setRefreshingIds((prev) => ({ ...prev, [result.profileId]: true }));
    try {
      const outcome = await onRefreshModels(result.profileId);
      if (!mountedRef.current || outcome.status === "stale") return;
      if (outcome.status === "updated") {
        const refreshedProfile = outcome.runtimeStatus.profiles.find(
          (p) => p.id === result.profileId,
        );
        const syncedCount = refreshedProfile?.syncedModels.length ?? 0;
        setPageError(null);
        setPageFeedback(`配置已保存，已同步 ${syncedCount} 个模型`);
        return;
      }
      setPageFeedback(null);
      setPageError({
        ...outcome.error,
        message: `配置已保存，但模型同步失败：${outcome.error.message}。可稍后重试同步或手动添加模型`,
      });
    } catch (error) {
      if (!mountedRef.current) return;
      const normalized = normalizeIpcError(error);
      setPageFeedback(null);
      setPageError({
        ...normalized,
        message: `配置已保存，但模型同步失败：${normalized.message}。可稍后重试同步或手动添加模型`,
      });
    } finally {
      if (mountedRef.current) {
        setRefreshingIds((prev) => ({ ...prev, [result.profileId]: false }));
      }
    }
  }

  async function handleRefreshProfileModels(profile: ProviderProfileDto) {
    if (!configReady || interactionLocked || !profile.supportsModelListing) return;
    if (refreshingIds[profile.id]) return;

    setRefreshingIds((prev) => ({ ...prev, [profile.id]: true }));
    setPageError(null);
    setPageFeedback(`正在同步「${profile.name}」模型…`);
    try {
      const outcome = await onRefreshModels(profile.id);
      if (!mountedRef.current || outcome.status === "stale") return;
      if (outcome.status === "updated") {
        invalidateProfileProbes(profile.id);
        const updated = outcome.runtimeStatus.profiles.find((p) => p.id === profile.id);
        const count = updated?.syncedModels.length ?? 0;
        setPageFeedback(`「${profile.name}」已同步 ${count} 个模型`);
        return;
      }
      setPageFeedback(null);
      setPageError(outcome.error);
    } catch (error) {
      if (!mountedRef.current) return;
      setPageFeedback(null);
      setPageError(normalizeIpcError(error));
    } finally {
      if (mountedRef.current) {
        setRefreshingIds((prev) => ({ ...prev, [profile.id]: false }));
      }
    }
  }

  const listStatusNote = !isDesktop
    ? "桌面应用中可用"
    : runtimeError && runtimeStatus === null
      ? null
      : runtimeLoading || runtimeStatus === null
        ? "正在读取服务商配置"
        : null;

  const isSearching = tokenizeQuery(searchQuery).length > 0;
  const matchesSectionOverview =
    !isSearching || matchesQuery(searchQuery, PROVIDERS_SECTION_KEYWORDS);
  const visibleProfiles = matchesSectionOverview
    ? profiles
    : profiles.filter((profile) => profileMatchesQuery(profile, searchQuery));

  const configuredPresetIds = new Set(profiles.map((p) => p.preset));
  const quickAddPresets: ReadonlyArray<{ id: ProviderPresetId; name: string }> = [
    ...providerPresets
      .filter((preset) => profiles.length === 0 || !configuredPresetIds.has(preset.id))
      .map((preset) => ({ id: preset.id as ProviderPresetId, name: preset.name })),
    { id: "custom", name: "自定义" },
  ];

  const sectionAlertMessage =
    isDesktop && runtimeError && runtimeStatus === null
      ? `无法读取服务商配置：${runtimeError.message}`
      : (pageError?.message ?? null);

  return (
    <div className="space-y-6">
      <div className="space-y-2.5">
        <div className="flex items-center justify-between gap-3 px-1">
          <div className="flex min-w-0 items-center gap-2">
            <h2 className="text-meta font-medium text-fg-secondary">已添加服务商</h2>
            {pageFeedback && (
              <span role="status" className="truncate text-meta text-fg-secondary">
                {pageFeedback}
              </span>
            )}
          </div>
          {matchesSectionOverview && (
            <Button
              variant="outline"
              size="sm"
              className="shrink-0"
              disabled={!configReady}
              onClick={() => openNewEditor()}
            >
              <Plus size={13} strokeWidth={1.6} aria-hidden />
              <span>添加服务商</span>
            </Button>
          )}
        </div>

        {listStatusNote && (
          <div
            role="status"
            className="rounded-md border border-hairline bg-surface-subtle px-4 py-3 text-ui text-fg-secondary"
          >
            {listStatusNote}
          </div>
        )}

        {configReady && profiles.length === 0 && (
          <div
            aria-label="快速接入服务商"
            className="grid grid-cols-1 gap-2.5 sm:grid-cols-2"
          >
            {quickAddPresets.map((item) => (
              <button
                key={item.id}
                type="button"
                disabled={!configReady}
                onClick={() => openNewEditor(item.id)}
                className="flex min-w-0 items-center gap-3 rounded-md bg-surface-raised px-3.5 py-2.5 text-left shadow-card transition-colors duration-140 ease-apple hover:bg-fill-hover focus-visible:ring-2 focus-visible:ring-accent focus-visible:outline-none disabled:pointer-events-none disabled:opacity-50"
              >
                <ProviderIconTile preset={item.id} />
                <span className="truncate text-ui font-medium text-fg">{item.name}</span>
              </button>
            ))}
          </div>
        )}

        {visibleProfiles.length > 0 && (
          <div className="grid grid-cols-1 gap-3 md:grid-cols-2">
            {visibleProfiles.map((profile) => (
              <ProviderPlazaCard
                key={profile.id}
                profile={profile}
                configReady={configReady}
                refreshing={Boolean(refreshingIds[profile.id])}
                onRefresh={() => void handleRefreshProfileModels(profile)}
                onEdit={() => openEditEditor(profile)}
                onDelete={() => openDeleteDialog(profile)}
              />
            ))}
          </div>
        )}
      </div>

      {sectionAlertMessage && (
        <div role="alert" className="rounded-sm bg-danger-soft px-3 py-2 text-ui text-danger">
          {sectionAlertMessage}
        </div>
      )}

      {configReady && profiles.length > 0 && matchesSectionOverview && quickAddPresets.length > 0 && (
        <div className="space-y-2.5">
          <h2 className="px-1 text-meta font-medium text-fg-secondary">快速添加</h2>
          <div className="grid grid-cols-2 gap-2 sm:grid-cols-3">
            {quickAddPresets.map((item) => (
              <button
                key={item.id}
                type="button"
                disabled={!configReady}
                onClick={() => openNewEditor(item.id)}
                className="flex h-10 min-w-0 items-center gap-2.5 rounded-sm bg-surface-raised px-3 text-left text-fg shadow-card transition-colors duration-140 ease-apple hover:bg-fill-hover focus-visible:ring-2 focus-visible:ring-accent focus-visible:outline-none disabled:pointer-events-none disabled:opacity-50"
              >
                <ProviderIcon preset={item.id} size={18} />
                <span className="truncate text-ui font-medium text-fg">{item.name}</span>
              </button>
            ))}
          </div>
        </div>
      )}

      <DefaultModelAndReasoningGroup
        isDesktop={isDesktop}
        runtimeStatus={runtimeStatus}
        onSetDefaultModelPolicy={onSetDefaultModelPolicy}
        onSetDefaultReasoningEffort={onSetDefaultReasoningEffort}
      />

      {configReady && visibleProfiles.length > 0 && onTestModel && (
        <ModelTestSection
          profiles={visibleProfiles}
          configReady={configReady}
          probeStates={probeMap}
          batchRunning={batchRunning}
          onTestSingle={(profile, modelId) => void testSingleModel(profile, modelId)}
          onTestBatch={(targets) => void testBatchModels(targets)}
          onStopBatch={stopBatchTest}
          onClearResults={clearProbeResults}
        />
      )}

      {editorInitialDraft && (
        <ProviderProfileDialog
          key={`${editorInitialDraft.isNew ? "new" : "edit"}:${editorInitialDraft.id}`}
          initialDraft={editorInitialDraft}
          providerPresets={providerPresets}
          existingProfileIds={profiles.map((p) => p.id)}
          existingProfileNames={profiles.map((p) => p.name)}
          liveProfile={liveEditingProfile}
          configReady={configReady}
          onClose={() => setEditorInitialDraft(null)}
          onSaved={(result) => void handleProfileSaved(result)}
          onSaveProfile={onSaveProfile}
          onSyncModels={onSyncModels}
          onKeyCleared={invalidateProfileProbes}
        />
      )}

      {deleteTarget && (
        <ProviderDeleteDialog
          key={deleteTarget.id}
          target={deleteTarget}
          configReady={configReady}
          onClose={() => setDeleteTarget(null)}
          onDeleted={(deletedId) => {
            invalidateProfileProbes(deletedId);
            if (editorInitialDraft?.id === deletedId) {
              setEditorInitialDraft(null);
            }
            setDeleteTarget(null);
            setPageError(null);
            setPageFeedback("已删除服务商并清除密钥");
          }}
          onDeleteProfile={onDeleteProfile}
        />
      )}
    </div>
  );
}
