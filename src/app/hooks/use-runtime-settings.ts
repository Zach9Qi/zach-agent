import { useEffect, useState } from "react";

import {
  deleteProviderProfile,
  getRuntimeStatus,
  getSecurityPolicy,
  normalizeIpcError,
  saveProviderProfile,
  saveSecurityPolicy,
  setActiveModel,
  setMaxSteps,
  setModelReasoningEffort,
  syncProviderModels,
} from "@/services/chat";
import type { IpcError, Platform } from "@/types/ipc-common";
import type { SaveSecurityPolicyInput, SecurityPolicyDto } from "@/types/ipc-policy";
import type {
  ReasoningEffort,
  RuntimeStatusDto,
  SaveProviderProfileInput,
  SyncProviderModelsInput,
  SyncProviderModelsResult,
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

  async function handleSaveProfile(input: SaveProviderProfileInput): Promise<void> {
    const updated = await saveProviderProfile(input);
    applyUpdatedRuntimeStatus(updated);
  }

  async function handleDeleteProfile(profileId: string): Promise<void> {
    const updated = await deleteProviderProfile({ profileId });
    applyUpdatedRuntimeStatus(updated);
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

  async function handleSetMaxSteps(maxSteps: number | null): Promise<void> {
    const updated = await setMaxSteps({ maxSteps });
    applyUpdatedRuntimeStatus(updated);
  }

  async function handleSyncModels(
    input: SyncProviderModelsInput,
  ): Promise<SyncProviderModelsResult> {
    return syncProviderModels(input);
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
    handleSetMaxSteps,
    handleSyncModels,
    handleSaveSecurityPolicy,
  };
}
