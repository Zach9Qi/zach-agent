import { useEffect, useRef, useState } from "react";

import type { RefreshProviderModelsOutcome } from "@/features/settings/provider-profile-draft";
import {
  deleteProviderProfile,
  getRuntimeStatus,
  getSecurityPolicy,
  normalizeIpcError,
  refreshProviderModels,
  saveProviderProfile,
  saveSecurityPolicy,
  setActiveModel,
  setMaxSteps,
  setModelFavorite,
  setModelReasoningEffort,
  syncProviderModels,
  testProviderModel,
} from "@/services/chat";
import type { IpcError, Platform } from "@/types/ipc-common";
import type { SaveSecurityPolicyInput, SecurityPolicyDto } from "@/types/ipc-policy";
import type {
  ReasoningEffort,
  RuntimeStatusDto,
  SaveProviderProfileInput,
  SyncProviderModelsInput,
  SyncProviderModelsResult,
  TestProviderModelInput,
  TestProviderModelResult,
} from "@/types/ipc-provider";

import { detectFallbackPlatform } from "./session-helpers";

export interface UseRuntimeSettingsOptions {
  isDesktop: boolean;
  onApiKeyReady: () => void;
}

export function useRuntimeSettings({ isDesktop, onApiKeyReady }: UseRuntimeSettingsOptions) {
  const [runtimeStatus, setRuntimeStatus] = useState<RuntimeStatusDto | null>(null);
  const [runtimeLoading, setRuntimeLoading] = useState(isDesktop);
  const [runtimeError, setRuntimeError] = useState<IpcError | null>(null);

  const [securityPolicy, setSecurityPolicy] = useState<SecurityPolicyDto | null>(null);
  const [securityPolicyLoading, setSecurityPolicyLoading] = useState(isDesktop);
  const [securityPolicyError, setSecurityPolicyError] = useState<IpcError | null>(null);
  // 按 profileId 维护常驻单调递增序号表：每次发起刷新、保存或删除均递增，拦截先发后到的过期刷新回写。
  const profileEpochRef = useRef<Map<string, number>>(new Map());

  useEffect(() => {
    if (!isDesktop) return;
    let active = true;
    getRuntimeStatus().then(
      (status) => {
        if (!active) return;
        setRuntimeStatus(status);
        setRuntimeError(null);
        setRuntimeLoading(false);
      },
      (error: unknown) => {
        if (!active) return;
        setRuntimeError(normalizeIpcError(error));
        setRuntimeLoading(false);
      },
    );
    getSecurityPolicy().then(
      (policy) => {
        if (!active) return;
        setSecurityPolicy(policy);
        setSecurityPolicyError(null);
        setSecurityPolicyLoading(false);
      },
      (error: unknown) => {
        if (!active) return;
        setSecurityPolicyError(normalizeIpcError(error));
        setSecurityPolicyLoading(false);
      },
    );
    return () => {
      active = false;
    };
  }, [isDesktop]);

  function applyUpdatedRuntimeStatus(updated: RuntimeStatusDto) {
    setRuntimeStatus(updated);
    setRuntimeError(null);
    const activeProfile = updated.activeProfileId
      ? updated.profiles.find((p) => p.id === updated.activeProfileId)
      : undefined;
    if (activeProfile?.apiKeyConfigured) {
      onApiKeyReady();
    }
  }

  function bumpProfileEpoch(profileId: string): number {
    const next = (profileEpochRef.current.get(profileId) ?? 0) + 1;
    profileEpochRef.current.set(profileId, next);
    return next;
  }

  function isLatestProfileEpoch(profileId: string, epoch: number): boolean {
    return profileEpochRef.current.get(profileId) === epoch;
  }

  async function handleSaveProfile(input: SaveProviderProfileInput): Promise<RuntimeStatusDto> {
    const updated = await saveProviderProfile(input);
    bumpProfileEpoch(input.id.trim());
    applyUpdatedRuntimeStatus(updated);
    return updated;
  }

  async function handleDeleteProfile(profileId: string): Promise<void> {
    const updated = await deleteProviderProfile({ profileId });
    bumpProfileEpoch(profileId.trim());
    applyUpdatedRuntimeStatus(updated);
  }

  async function handleRefreshModels(profileId: string): Promise<RefreshProviderModelsOutcome> {
    const normalizedId = profileId.trim();
    const epoch = bumpProfileEpoch(normalizedId);
    try {
      const updated = await refreshProviderModels({ profileId: normalizedId });
      if (!isLatestProfileEpoch(normalizedId, epoch)) {
        return { status: "stale" };
      }
      applyUpdatedRuntimeStatus(updated);
      return { status: "updated", runtimeStatus: updated };
    } catch (error) {
      if (!isLatestProfileEpoch(normalizedId, epoch)) {
        return { status: "stale" };
      }
      return { status: "error", error: normalizeIpcError(error) };
    }
  }

  async function handleSelectActiveModel(profileId: string, model: string): Promise<void> {
    const updated = await setActiveModel({ profileId, model });
    applyUpdatedRuntimeStatus(updated);
  }

  async function handleSetModelReasoningEffort(
    profileId: string,
    model: string,
    effort: ReasoningEffort | null,
  ): Promise<void> {
    const updated = await setModelReasoningEffort({ profileId, model, effort });
    applyUpdatedRuntimeStatus(updated);
  }

  async function handleSetModelFavorite(
    profileId: string,
    model: string,
    favorite: boolean,
  ): Promise<void> {
    const updated = await setModelFavorite({ profileId, model, favorite });
    applyUpdatedRuntimeStatus(updated);
  }

  async function handleSetMaxSteps(maxSteps: number | null): Promise<void> {
    const updated = await setMaxSteps({ maxSteps });
    applyUpdatedRuntimeStatus(updated);
  }

  async function handleSyncModels(
    input: SyncProviderModelsInput,
  ): Promise<SyncProviderModelsResult> {
    return syncProviderModels(input);
  }

  async function handleTestModel(input: TestProviderModelInput): Promise<TestProviderModelResult> {
    return testProviderModel(input);
  }

  async function handleSaveSecurityPolicy(input: SaveSecurityPolicyInput): Promise<void> {
    const updated = await saveSecurityPolicy(input);
    setSecurityPolicy(updated);
    setSecurityPolicyError(null);
  }

  const effectivePlatform: Platform | null = runtimeStatus
    ? runtimeStatus.platform
    : isDesktop && runtimeError
      ? detectFallbackPlatform()
      : null;

  return {
    runtimeStatus,
    runtimeLoading,
    runtimeError,
    securityPolicy,
    securityPolicyLoading,
    securityPolicyError,
    effectivePlatform,
    handleSaveProfile,
    handleDeleteProfile,
    handleSelectActiveModel,
    handleSetModelReasoningEffort,
    handleSetModelFavorite,
    handleSetMaxSteps,
    handleSyncModels,
    handleRefreshModels,
    handleTestModel,
    handleSaveSecurityPolicy,
  };
}
