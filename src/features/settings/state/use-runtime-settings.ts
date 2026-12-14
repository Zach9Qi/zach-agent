import { useCallback, useEffect, useRef, useState } from "react";

import { normalizeIpcError } from "@/services/ipc-error";
import {
  applyChatDefaults,
  deleteProviderProfile,
  getRuntimeStatus,
  getSecurityPolicy,
  getTerminalShells,
  refreshProviderModels,
  revokeWorkspaceTrust,
  saveProviderProfile,
  saveSecurityPolicy,
  setActiveModel,
  setCompactionSettings,
  setDefaultModelPolicy,
  setDefaultReasoningEffort,
  setMaxSteps,
  setModelFavorite,
  setReasoningEffort,
  setTerminalShell,
  setWorkspaceContentTrust,
  syncProviderModels,
  testProviderModel,
} from "@/services/settings";
import { detectFallbackPlatform } from "@/shared/platform";
import type { ApprovalMode, IpcError, Platform } from "@/types/ipc-common";
import type {
  RevokeWorkspaceTrustInput,
  SaveSecurityPolicyInput,
  SecurityPolicyDto,
  SetWorkspaceContentTrustInput,
} from "@/types/ipc-policy";
import type {
  ReasoningEffort,
  RuntimeStatusDto,
  SaveProviderProfileInput,
  SetCompactionSettingsInput,
  SetDefaultModelPolicyInput,
  SyncProviderModelsInput,
  SyncProviderModelsResult,
  TestProviderModelInput,
  TestProviderModelResult,
} from "@/types/ipc-provider";
import type { TerminalShellPreference, TerminalShellsDto } from "@/types/ipc-terminal";

import type { RefreshProviderModelsOutcome } from "../provider-profile-draft";
import type {
  SettingsRuntimeSlice,
  SettingsSecuritySlice,
  SettingsTerminalSlice,
} from "../SettingsView";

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

  const [terminalShells, setTerminalShells] = useState<TerminalShellsDto | null>(null);
  const [terminalShellsLoading, setTerminalShellsLoading] = useState(false);
  const [terminalShellsError, setTerminalShellsError] = useState<IpcError | null>(null);
  // 按 profileId 维护常驻单调递增序号表：每次发起刷新、保存或删除均递增，拦截先发后到的过期刷新回写。
  const profileEpochRef = useRef<Map<string, number>>(new Map());
  // 每次主动变更或拉取递增，确保发送消息后的后台刷新不会用过期快照覆盖更新后的配置。
  const statusSeqRef = useRef(0);
  // 安全策略读取与保存/撤销共享单调序号，防止并发刷新用旧快照覆盖刚写入的工作区信任。
  const securityPolicySeqRef = useRef(0);
  // 全应用共享的安全策略串行写入/刷新队列：跨聊天工作区与设置页排序执行，杜绝并发落盘互相覆盖。
  const securityQueueRef = useRef<{
    running: boolean;
    items: Array<() => Promise<void>>;
  }>({
    running: false,
    items: [],
  });
  // 终端 shell 拉取与写入共享单调序号，拦截过期探测回写刚保存的新值。
  const terminalShellSeqRef = useRef(0);
  const mountedRef = useRef(true);
  const onApiKeyReadyRef = useRef(onApiKeyReady);

  useEffect(() => {
    onApiKeyReadyRef.current = onApiKeyReady;
  }, [onApiKeyReady]);

  useEffect(() => {
    mountedRef.current = true;
    return () => {
      mountedRef.current = false;
    };
  }, []);

  useEffect(() => {
    if (!isDesktop) return;
    let active = true;
    const initSeq = statusSeqRef.current;
    getRuntimeStatus().then(
      (status) => {
        if (!active || statusSeqRef.current !== initSeq) return;
        setRuntimeStatus(status);
        setRuntimeError(null);
        setRuntimeLoading(false);
      },
      (error: unknown) => {
        if (!active || statusSeqRef.current !== initSeq) return;
        setRuntimeError(normalizeIpcError(error));
        setRuntimeLoading(false);
      },
    );
    const policySeq = securityPolicySeqRef.current;
    getSecurityPolicy().then(
      (policy) => {
        if (!active || securityPolicySeqRef.current !== policySeq) return;
        setSecurityPolicy(policy);
        setSecurityPolicyError(null);
        setSecurityPolicyLoading(false);
      },
      (error: unknown) => {
        if (!active || securityPolicySeqRef.current !== policySeq) return;
        setSecurityPolicyError(normalizeIpcError(error));
        setSecurityPolicyLoading(false);
      },
    );
    const shellSeq = terminalShellSeqRef.current;
    getTerminalShells().then(
      (shells) => {
        if (!active || terminalShellSeqRef.current !== shellSeq) return;
        setTerminalShells(shells);
        setTerminalShellsError(null);
        setTerminalShellsLoading(false);
      },
      (error: unknown) => {
        if (!active || terminalShellSeqRef.current !== shellSeq) return;
        setTerminalShellsError(normalizeIpcError(error));
        setTerminalShellsLoading(false);
      },
    );
    return () => {
      active = false;
    };
  }, [isDesktop]);

  const applyUpdatedRuntimeStatus = useCallback((updated: RuntimeStatusDto) => {
    statusSeqRef.current += 1;
    setRuntimeStatus(updated);
    setRuntimeError(null);
    const activeProfile = updated.activeProfileId
      ? updated.profiles.find((p) => p.id === updated.activeProfileId)
      : undefined;
    if (activeProfile?.apiKeyConfigured) {
      onApiKeyReadyRef.current();
    }
  }, []);

  const refreshRuntimeStatus = useCallback(() => {
    if (!isDesktop) return;
    const seq = ++statusSeqRef.current;
    getRuntimeStatus().then(
      (status) => {
        if (!mountedRef.current || statusSeqRef.current !== seq) return;
        setRuntimeStatus(status);
        setRuntimeError(null);
      },
      () => {
        // 后台同步失败不打断当前对话流，保持既有状态快照。
      },
    );
  }, [isDesktop]);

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
    const seq = ++statusSeqRef.current;
    const updated = await setActiveModel({ profileId, model });
    if (!mountedRef.current || statusSeqRef.current !== seq) return;
    applyUpdatedRuntimeStatus(updated);
  }

  async function handleSetReasoningEffort(effort: ReasoningEffort | null): Promise<void> {
    const seq = ++statusSeqRef.current;
    const updated = await setReasoningEffort({ effort });
    if (!mountedRef.current || statusSeqRef.current !== seq) return;
    applyUpdatedRuntimeStatus(updated);
  }

  async function handleSetDefaultModelPolicy(
    input: SetDefaultModelPolicyInput,
  ): Promise<RuntimeStatusDto | undefined> {
    const seq = ++statusSeqRef.current;
    const updated = await setDefaultModelPolicy(input);
    if (!mountedRef.current || statusSeqRef.current !== seq) return undefined;
    applyUpdatedRuntimeStatus(updated);
    return updated;
  }

  async function handleSetDefaultReasoningEffort(
    effort: ReasoningEffort | null,
  ): Promise<RuntimeStatusDto | undefined> {
    const seq = ++statusSeqRef.current;
    const updated = await setDefaultReasoningEffort({ effort });
    if (!mountedRef.current || statusSeqRef.current !== seq) return undefined;
    applyUpdatedRuntimeStatus(updated);
    return updated;
  }

  const handleApplyChatDefaults = useCallback(async (): Promise<RuntimeStatusDto | undefined> => {
    if (!isDesktop) return undefined;
    const seq = ++statusSeqRef.current;
    const updated = await applyChatDefaults();
    if (!mountedRef.current || statusSeqRef.current !== seq) return undefined;
    applyUpdatedRuntimeStatus(updated);
    return updated;
  }, [applyUpdatedRuntimeStatus, isDesktop]);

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

  async function handleSetCompactionSettings(
    input: SetCompactionSettingsInput,
  ): Promise<RuntimeStatusDto> {
    const updated = await setCompactionSettings(input);
    applyUpdatedRuntimeStatus(updated);
    return updated;
  }

  async function handleSyncModels(
    input: SyncProviderModelsInput,
  ): Promise<SyncProviderModelsResult> {
    return syncProviderModels(input);
  }

  async function handleTestModel(input: TestProviderModelInput): Promise<TestProviderModelResult> {
    return testProviderModel(input);
  }

  const refreshTerminalShells = useCallback(() => {
    if (!isDesktop) return;
    const seq = ++terminalShellSeqRef.current;
    setTerminalShellsLoading(true);
    setTerminalShellsError(null);
    getTerminalShells().then(
      (shells) => {
        if (!mountedRef.current || terminalShellSeqRef.current !== seq) return;
        setTerminalShells(shells);
        setTerminalShellsError(null);
        setTerminalShellsLoading(false);
      },
      (error: unknown) => {
        if (!mountedRef.current || terminalShellSeqRef.current !== seq) return;
        setTerminalShellsError(normalizeIpcError(error));
        setTerminalShellsLoading(false);
      },
    );
  }, [isDesktop]);

  async function handleSetTerminalShell(
    shell: TerminalShellPreference | null,
  ): Promise<TerminalShellsDto> {
    const seq = ++terminalShellSeqRef.current;
    try {
      const updated = await setTerminalShell({ shell });
      if (mountedRef.current && terminalShellSeqRef.current === seq) {
        setTerminalShells(updated);
        setTerminalShellsError(null);
        setTerminalShellsLoading(false);
      }
      return updated;
    } catch (error) {
      const normalized = normalizeIpcError(error);
      if (mountedRef.current && terminalShellSeqRef.current === seq) {
        setTerminalShellsLoading(false);
        if (normalized.code === "INVALID_INPUT") {
          refreshTerminalShells();
        }
      }
      throw normalized;
    }
  }

  const enqueueSecurityTask = useCallback(<T>(task: () => Promise<T>): Promise<T> => {
    return new Promise<T>((resolve, reject) => {
      const runItem = async () => {
        try {
          resolve(await task());
        } catch (error) {
          reject(error);
        }
      };
      const queue = securityQueueRef.current;
      if (queue.running) {
        queue.items.push(runItem);
        return;
      }
      queue.running = true;
      void (async () => {
        try {
          await runItem();
          while (queue.items.length > 0) {
            const next = queue.items.shift();
            if (next) {
              await next();
            }
          }
        } finally {
          queue.running = false;
        }
      })();
    });
  }, []);

  const refreshSecurityPolicy = useCallback(() => {
    if (!isDesktop) return;
    void enqueueSecurityTask(async () => {
      const seq = ++securityPolicySeqRef.current;
      try {
        const policy = await getSecurityPolicy();
        if (!mountedRef.current || securityPolicySeqRef.current !== seq) return;
        setSecurityPolicy(policy);
        setSecurityPolicyError(null);
        setSecurityPolicyLoading(false);
      } catch {
        // 后台同步失败保持既有策略快照，避免设置页打开时闪烁覆盖。
      }
    });
  }, [enqueueSecurityTask, isDesktop]);

  const handleSaveSecurityPolicy = useCallback(
    (input: SaveSecurityPolicyInput): Promise<void> =>
      enqueueSecurityTask(async () => {
        const seq = ++securityPolicySeqRef.current;
        const updated = await saveSecurityPolicy(input);
        if (mountedRef.current && securityPolicySeqRef.current === seq) {
          setSecurityPolicy(updated);
          setSecurityPolicyError(null);
          setSecurityPolicyLoading(false);
        }
      }),
    [enqueueSecurityTask],
  );

  const handleRevokeWorkspaceTrust = useCallback(
    (input: RevokeWorkspaceTrustInput): Promise<SecurityPolicyDto> =>
      enqueueSecurityTask(async () => {
        const seq = ++securityPolicySeqRef.current;
        const updated = await revokeWorkspaceTrust(input);
        if (mountedRef.current && securityPolicySeqRef.current === seq) {
          setSecurityPolicy(updated);
          setSecurityPolicyError(null);
          setSecurityPolicyLoading(false);
        }
        return updated;
      }),
    [enqueueSecurityTask],
  );

  const handleSetWorkspaceContentTrust = useCallback(
    (input: SetWorkspaceContentTrustInput): Promise<SecurityPolicyDto> =>
      enqueueSecurityTask(async () => {
        const seq = ++securityPolicySeqRef.current;
        const updated = await setWorkspaceContentTrust(input);
        if (mountedRef.current && securityPolicySeqRef.current === seq) {
          setSecurityPolicy(updated);
          setSecurityPolicyError(null);
          setSecurityPolicyLoading(false);
        }
        return updated;
      }),
    [enqueueSecurityTask],
  );

  const effectivePlatform: Platform | null = runtimeStatus
    ? runtimeStatus.platform
    : isDesktop && runtimeError
      ? detectFallbackPlatform()
      : null;

  const defaultApprovalMode: ApprovalMode = securityPolicy?.defaultMode ?? "auto_edit";

  const settingsRuntime: SettingsRuntimeSlice = {
    status: runtimeStatus,
    loading: runtimeLoading,
    error: runtimeError,
    onSaveProfile: handleSaveProfile,
    onDeleteProfile: handleDeleteProfile,
    onSyncModels: handleSyncModels,
    onRefreshModels: handleRefreshModels,
    onTestModel: handleTestModel,
    onSetMaxSteps: handleSetMaxSteps,
    onSetCompactionSettings: handleSetCompactionSettings,
    onSetDefaultModelPolicy: handleSetDefaultModelPolicy,
    onSetDefaultReasoningEffort: handleSetDefaultReasoningEffort,
  };

  const settingsSecurity: SettingsSecuritySlice = {
    policy: securityPolicy,
    loading: securityPolicyLoading,
    error: securityPolicyError,
    onSavePolicy: handleSaveSecurityPolicy,
    onRevokeWorkspaceTrust: handleRevokeWorkspaceTrust,
    onSetWorkspaceContentTrust: handleSetWorkspaceContentTrust,
  };

  const settingsTerminal: SettingsTerminalSlice = {
    shells: terminalShells,
    loading: terminalShellsLoading,
    error: terminalShellsError,
    onSetShell: handleSetTerminalShell,
  };

  return {
    effectivePlatform,
    activeModel: runtimeStatus?.activeModel,
    defaultApprovalMode,
    securityPolicy,
    refreshRuntimeStatus,
    refreshSecurityPolicy,
    refreshTerminalShells,
    handleSelectActiveModel,
    handleSetWorkspaceContentTrust,
    setDefaultModelPolicy: handleSetDefaultModelPolicy,
    setDefaultReasoningEffort: handleSetDefaultReasoningEffort,
    applyChatDefaults: handleApplyChatDefaults,
    chatRuntime: {
      status: runtimeStatus,
      loading: runtimeLoading,
      error: runtimeError,
      terminalShellSyntax: terminalShells?.effective?.syntax ?? null,
      onSetReasoningEffort: handleSetReasoningEffort,
      onSetModelFavorite: handleSetModelFavorite,
    },
    settingsRuntime,
    settingsSecurity,
    settingsTerminal,
  };
}
