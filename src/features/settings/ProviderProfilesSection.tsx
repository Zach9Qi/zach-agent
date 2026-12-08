import { Plus } from "lucide-react";
import { useEffect, useRef, useState } from "react";

import { Button } from "@/lib/ui/button";
import { ProviderIcon, ProviderIconTile } from "@/lib/ui/provider-icon";
import { normalizeIpcError } from "@/services/chat";
import type { IpcError } from "@/types/ipc-common";
import type {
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
  buildTestModelPayloadFromProfile,
  createDraftFromProfile,
  createNewDraft,
  type ProfileDraft,
  type RefreshProviderModelsOutcome,
} from "./provider-profile-draft";
import { ProviderDeleteDialog } from "./ProviderDeleteDialog";
import { ProviderPlazaCard } from "./ProviderPlazaCard";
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
  onTestModel?: (input: TestProviderModelInput) => Promise<TestProviderModelResult>;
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
  onTestModel,
}: ProviderProfilesSectionProps) {
  const [editorInitialDraft, setEditorInitialDraft] = useState<ProfileDraft | null>(null);
  const [deleteTarget, setDeleteTarget] = useState<ProviderProfileDto | null>(null);
  const [expandedOverrides, setExpandedOverrides] = useState<Record<string, boolean>>({});
  const [switchingKey, setSwitchingKey] = useState<string | null>(null);
  const [refreshingIds, setRefreshingIds] = useState<Record<string, boolean>>({});
  const [probeMap, setProbeMap] = useState<Record<string, ModelProbeState>>({});
  const [pageError, setPageError] = useState<IpcError | null>(null);
  const [pageFeedback, setPageFeedback] = useState<string | null>(null);

  const mountedRef = useRef(true);
  const probeSeqRef = useRef<Map<string, number>>(new Map());
  const profileEpochRef = useRef<Map<string, number>>(new Map());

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

  function invalidateProfileProbes(profileId: string) {
    const nextEpoch = (profileEpochRef.current.get(profileId) ?? 0) + 1;
    profileEpochRef.current.set(profileId, nextEpoch);
    const prefix = `${profileId}::`;
    setProbeMap((prev) => {
      let changed = false;
      const next: Record<string, ModelProbeState> = {};
      for (const [key, value] of Object.entries(prev)) {
        if (key.startsWith(prefix)) {
          changed = true;
        } else {
          next[key] = value;
        }
      }
      return changed ? next : prev;
    });
  }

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
    invalidateProfileProbes(result.profileId);
    setExpandedOverrides((prev) => ({ ...prev, [result.profileId]: true }));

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

  async function handleSelectModel(profile: ProviderProfileDto, modelId: string) {
    if (!configReady || interactionLocked) return;
    if (profile.id === activeProfileId && modelId === activeModel) return;

    const key = `${profile.id}:${modelId}`;
    setSwitchingKey(key);
    setPageError(null);
    setPageFeedback(null);
    try {
      await onSelectActiveModel(profile.id, modelId);
      if (!mountedRef.current) return;
      setPageFeedback(`已切换为「${profile.name} · ${modelId}」`);
    } catch (error) {
      if (!mountedRef.current) return;
      setPageError(normalizeIpcError(error));
    } finally {
      if (mountedRef.current) {
        setSwitchingKey(null);
      }
    }
  }

  async function handleTestProfileModel(profile: ProviderProfileDto, modelId: string) {
    if (!configReady || !onTestModel) return;
    const key = `${profile.id}::${modelId}`;
    const seq = (probeSeqRef.current.get(key) ?? 0) + 1;
    probeSeqRef.current.set(key, seq);
    const epoch = profileEpochRef.current.get(profile.id) ?? 0;

    setProbeMap((prev) => ({ ...prev, [key]: { status: "testing" } }));
    try {
      const result = await onTestModel(buildTestModelPayloadFromProfile(profile, modelId));
      if (
        !mountedRef.current ||
        probeSeqRef.current.get(key) !== seq ||
        (profileEpochRef.current.get(profile.id) ?? 0) !== epoch
      ) {
        return;
      }
      setProbeMap((prev) => ({
        ...prev,
        [key]: { status: "ok", latencyMs: result.latencyMs },
      }));
    } catch (error) {
      if (
        !mountedRef.current ||
        probeSeqRef.current.get(key) !== seq ||
        (profileEpochRef.current.get(profile.id) ?? 0) !== epoch
      ) {
        return;
      }
      setProbeMap((prev) => ({
        ...prev,
        [key]: { status: "error", message: normalizeIpcError(error).message },
      }));
    }
  }

  function extractProfileProbes(profileId: string): Record<string, ModelProbeState> {
    const prefix = `${profileId}::`;
    const result: Record<string, ModelProbeState> = {};
    for (const [key, value] of Object.entries(probeMap)) {
      if (key.startsWith(prefix)) {
        result[key.slice(prefix.length)] = value;
      }
    }
    return result;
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
    !isSearching || matchSettingsQuery(searchQuery, PROVIDERS_SECTION_KEYWORDS);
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
              disabled={!configReady || listBusy}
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
                disabled={!configReady || listBusy}
                onClick={() => openNewEditor(item.id)}
                className="flex min-w-0 items-center gap-3 rounded-md border border-hairline bg-surface-subtle px-3.5 py-2.5 text-left transition-colors duration-140 ease-apple hover:border-border-strong hover:bg-fill-hover focus-visible:ring-2 focus-visible:ring-accent focus-visible:outline-none disabled:pointer-events-none disabled:opacity-50"
              >
                <ProviderIconTile preset={item.id} />
                <span className="truncate text-ui font-medium text-fg">{item.name}</span>
              </button>
            ))}
          </div>
        )}

        {visibleProfiles.length > 0 && (
          <div className="space-y-3">
            {visibleProfiles.map((profile) => {
              const isCurrent = profile.id === activeProfileId;
              const defaultExpanded =
                isCurrent || profiles.length === 1 || (isSearching && !matchesSectionOverview);
              const expanded = expandedOverrides[profile.id] ?? defaultExpanded;

              return (
                <ProviderPlazaCard
                  key={profile.id}
                  profile={profile}
                  isCurrent={isCurrent}
                  activeModel={activeModel}
                  expanded={expanded}
                  configReady={configReady}
                  listBusy={listBusy}
                  refreshing={Boolean(refreshingIds[profile.id])}
                  probeStates={extractProfileProbes(profile.id)}
                  canTestModel={Boolean(onTestModel)}
                  onToggleExpand={() =>
                    setExpandedOverrides((prev) => ({
                      ...prev,
                      [profile.id]: !expanded,
                    }))
                  }
                  onRefresh={() => void handleRefreshProfileModels(profile)}
                  onEdit={() => openEditEditor(profile)}
                  onDelete={() => openDeleteDialog(profile)}
                  onSelectModel={(modelId) => void handleSelectModel(profile, modelId)}
                  onTestModel={(modelId) => void handleTestProfileModel(profile, modelId)}
                />
              );
            })}
          </div>
        )}
      </div>

      {configReady && profiles.length > 0 && matchesSectionOverview && quickAddPresets.length > 0 && (
        <div className="space-y-2.5">
          <h2 className="px-1 text-meta font-medium text-fg-secondary">快速添加</h2>
          <div className="grid grid-cols-2 gap-2 sm:grid-cols-3">
            {quickAddPresets.map((item) => (
              <button
                key={item.id}
                type="button"
                disabled={!configReady || listBusy}
                onClick={() => openNewEditor(item.id)}
                className="flex h-10 min-w-0 items-center gap-2.5 rounded-sm border border-hairline bg-surface-subtle px-3 text-left text-fg transition-colors duration-140 ease-apple hover:border-border-strong hover:bg-fill-hover focus-visible:ring-2 focus-visible:ring-accent focus-visible:outline-none disabled:pointer-events-none disabled:opacity-50"
              >
                <ProviderIcon preset={item.id} size={18} />
                <span className="truncate text-ui font-medium text-fg">{item.name}</span>
              </button>
            ))}
          </div>
        </div>
      )}

      {isDesktop && runtimeError && runtimeStatus === null && (
        <div role="alert" className="rounded-sm bg-danger-soft px-3 py-2 text-ui text-danger">
          无法读取服务商配置：{runtimeError.message}
        </div>
      )}

      {pageError && (
        <div role="alert" className="rounded-sm bg-danger-soft px-3 py-2 text-ui text-danger">
          {pageError.message}
        </div>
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
          onKeyCleared={invalidateProfileProbes}
          {...(onTestModel ? { onTestModel } : {})}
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
