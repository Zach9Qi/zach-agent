import { act, renderHook } from "@testing-library/react";
import { afterEach, describe, expect, it, vi } from "vitest";

import type { SecurityPolicyDto } from "@/types/ipc-policy";
import type { RuntimeStatusDto } from "@/types/ipc-provider";
import type { TerminalShellsDto } from "@/types/ipc-terminal";

import { useRuntimeSettings } from "./use-runtime-settings";

function makePolicy(): SecurityPolicyDto {
  return {
    defaultMode: "auto_edit",
    protectedPaths: ["**/.env"],
    defaultProtectedPaths: ["**/.env"],
    workspaceTrust: {},
  };
}

function makeStatus(overrides: Partial<RuntimeStatusDto> = {}): RuntimeStatusDto {
  return {
    platform: "windows",
    activeProfileId: "default",
    activeModel: "gpt-4o",
    defaultModelMode: "recent",
    defaultModel: null,
    reasoningEffort: null,
    defaultReasoningEffort: "high",
    supportedReasoningEfforts: [],
    profiles: [
      {
        id: "default",
        name: "默认配置",
        preset: "openai",
        protocol: "openai_responses",
        baseUrl: "https://api.example.com/v1",
        maxOutputTokens: null,
        syncedModels: ["gpt-4o"],
        customModels: [],
        supportsModelListing: true,
        apiKeyConfigured: true,
        modelOverrides: {},
        resolvedModels: {},
      },
    ],
    providerPresets: [],
    favoriteModels: [],
    recentModels: [],
    maxSteps: null,
    autoCompactEnabled: true,
    autoCompactThresholdPercent: 80,
    ...overrides,
  };
}

function makeShells(selected: TerminalShellsDto["selected"] = null): TerminalShellsDto {
  return {
    selected,
    effective: null,
    selectedUnavailable: false,
    options: [],
  };
}

const getRuntimeStatusMock = vi.fn<() => Promise<RuntimeStatusDto>>();
const getSecurityPolicyMock = vi.fn<() => Promise<SecurityPolicyDto>>();
const getTerminalShellsMock = vi.fn<() => Promise<TerminalShellsDto>>();
const saveProviderProfileMock = vi.fn();
const deleteProviderProfileMock = vi.fn();
const refreshProviderModelsMock = vi.fn();
const saveSecurityPolicyMock = vi.fn();
const revokeWorkspaceTrustMock = vi.fn();
const setWorkspaceContentTrustMock = vi.fn();
const setTerminalShellMock = vi.fn();
const setDefaultModelPolicyMock = vi.fn();
const setDefaultReasoningEffortMock = vi.fn();
const applyChatDefaultsMock = vi.fn();

vi.mock("@/services/settings", () => ({
  getRuntimeStatus: () => getRuntimeStatusMock(),
  getSecurityPolicy: () => getSecurityPolicyMock(),
  getTerminalShells: () => getTerminalShellsMock(),
  saveProviderProfile: (input: unknown) => saveProviderProfileMock(input),
  deleteProviderProfile: (input: unknown) => deleteProviderProfileMock(input),
  refreshProviderModels: (input: unknown) => refreshProviderModelsMock(input),
  saveSecurityPolicy: (input: unknown) => saveSecurityPolicyMock(input),
  revokeWorkspaceTrust: (input: unknown) => revokeWorkspaceTrustMock(input),
  setWorkspaceContentTrust: (input: unknown) => setWorkspaceContentTrustMock(input),
  setTerminalShell: (input: unknown) => setTerminalShellMock(input),
  setDefaultModelPolicy: (input: unknown) => setDefaultModelPolicyMock(input),
  setDefaultReasoningEffort: (input: unknown) => setDefaultReasoningEffortMock(input),
  applyChatDefaults: () => applyChatDefaultsMock(),
  setActiveModel: vi.fn(),
  setCompactionSettings: vi.fn(),
  setMaxSteps: vi.fn(),
  setModelFavorite: vi.fn(),
  setReasoningEffort: vi.fn(),
  syncProviderModels: vi.fn(),
  testProviderModel: vi.fn(),
}));

function deferred<T>() {
  let resolve!: (value: T) => void;
  let reject!: (reason?: unknown) => void;
  const promise = new Promise<T>((res, rej) => {
    resolve = res;
    reject = rej;
  });
  return { promise, resolve, reject };
}

afterEach(() => {
  vi.clearAllMocks();
});

describe("useRuntimeSettings 纪元并发与序列号防覆盖守卫", () => {
  it("handleRefreshModels 遭遇并发保存、删除或新刷新时按 profileEpochRef 丢弃过期成功/失败响应", async () => {
    const baseStatus = makeStatus();
    getRuntimeStatusMock.mockResolvedValue(baseStatus);
    getSecurityPolicyMock.mockResolvedValue(makePolicy());
    getTerminalShellsMock.mockResolvedValue(makeShells());

    const onApiKeyReady = vi.fn();
    const { result } = renderHook(() => useRuntimeSettings({ isDesktop: true, onApiKeyReady }));
    await act(async () => {
      await Promise.resolve();
      await Promise.resolve();
    });

    const refreshModels = result.current.settingsRuntime.onRefreshModels;
    if (!refreshModels) throw new Error("expected onRefreshModels");

    // 1. 慢刷新进行中触发保存，保存生效后慢刷新即使成功也不得覆盖新配置，返回 { status: "stale" }
    const slowRefresh = deferred<RuntimeStatusDto>();
    const savedStatus: RuntimeStatusDto = { ...baseStatus, activeModel: "gpt-saved" };
    refreshProviderModelsMock.mockReturnValueOnce(slowRefresh.promise);
    saveProviderProfileMock.mockResolvedValueOnce(savedStatus);

    let staleOutcomePromise!: ReturnType<typeof refreshModels>;
    act(() => {
      staleOutcomePromise = refreshModels("default");
    });

    await act(async () => {
      await result.current.settingsRuntime.onSaveProfile({
        id: "default",
        name: "已保存配置",
        preset: "openai",
        syncedModels: [],
        customModels: ["gpt-saved"],
        modelOverrides: {},
      });
    });

    await act(async () => {
      slowRefresh.resolve({ ...baseStatus, activeModel: "old-synced" });
      expect(await staleOutcomePromise).toEqual({ status: "stale" });
    });
    expect(result.current.settingsRuntime.status?.activeModel).toBe("gpt-saved");

    // 2. 删除配置同样使在途刷新失败收敛为 { status: "stale" }（不得透出 error）
    const slowFailRefresh = deferred<RuntimeStatusDto>();
    refreshProviderModelsMock.mockReturnValueOnce(slowFailRefresh.promise);
    deleteProviderProfileMock.mockResolvedValueOnce({ ...baseStatus, activeProfileId: null, profiles: [] });

    let deleteStalePromise!: ReturnType<typeof refreshModels>;
    act(() => {
      deleteStalePromise = refreshModels("default");
    });
    await act(async () => {
      await result.current.settingsRuntime.onDeleteProfile("default");
      slowFailRefresh.reject(new Error("profile deleted"));
      expect(await deleteStalePromise).toEqual({ status: "stale" });
    });
    expect(result.current.settingsRuntime.status?.profiles).toEqual([]);
  });

  it("securityPolicySeqRef 与 terminalShellSeqRef 拦截早先慢回探测覆写刚保存的新值", async () => {
    const basePolicy = makePolicy();
    const baseShells = makeShells();
    const slowPolicy = deferred<SecurityPolicyDto>();
    const slowShells = deferred<TerminalShellsDto>();

    getRuntimeStatusMock.mockResolvedValue(makeStatus());
    getSecurityPolicyMock.mockReturnValueOnce(slowPolicy.promise);
    getTerminalShellsMock.mockResolvedValueOnce(baseShells);

    const { result } = renderHook(() => useRuntimeSettings({ isDesktop: true, onApiKeyReady: vi.fn() }));
    await act(async () => {
      await Promise.resolve();
    });

    // 在初始 getSecurityPolicy 尚未返回前保存 read_only 策略
    const savedPolicy: SecurityPolicyDto = { ...basePolicy, defaultMode: "read_only" };
    saveSecurityPolicyMock.mockResolvedValueOnce(savedPolicy);
    await act(async () => {
      await result.current.settingsSecurity.onSavePolicy({
        defaultMode: "read_only",
        protectedPaths: [],
      });
    });
    expect(result.current.settingsSecurity.policy?.defaultMode).toBe("read_only");

    // 初始慢探测迟到返回 auto_edit，必须被 securityPolicySeqRef 丢弃
    await act(async () => {
      slowPolicy.resolve({ ...basePolicy, defaultMode: "auto_edit" });
      await Promise.resolve();
    });
    expect(result.current.settingsSecurity.policy?.defaultMode).toBe("read_only");

    // 触发后台 refreshTerminalShells，再于其返回前写入新 shell，旧探测不得回写
    const setShell = result.current.settingsTerminal.onSetShell;
    if (!setShell) throw new Error("expected onSetShell");
    getTerminalShellsMock.mockReturnValueOnce(slowShells.promise);
    act(() => {
      result.current.refreshTerminalShells();
    });
    const newShells: TerminalShellsDto = { ...baseShells, selected: "bash" };
    setTerminalShellMock.mockResolvedValueOnce(newShells);
    await act(async () => {
      await setShell("bash");
      slowShells.resolve({ ...baseShells, selected: "pwsh" });
      await Promise.resolve();
    });
    expect(result.current.settingsTerminal.shells?.selected).toBe("bash");
  });

  it("statusSeqRef 拦截过期 setDefaultModelPolicy、setDefaultReasoningEffort 与 applyChatDefaults 覆写", async () => {
    const baseStatus = makeStatus();
    getRuntimeStatusMock.mockResolvedValue(baseStatus);
    getSecurityPolicyMock.mockResolvedValue(makePolicy());
    getTerminalShellsMock.mockResolvedValue(makeShells());

    const { result } = renderHook(() => useRuntimeSettings({ isDesktop: true, onApiKeyReady: vi.fn() }));
    await act(async () => {
      await Promise.resolve();
      await Promise.resolve();
    });

    const slowPolicy = deferred<RuntimeStatusDto>();
    const fastDefaults = deferred<RuntimeStatusDto>();
    setDefaultModelPolicyMock.mockReturnValueOnce(slowPolicy.promise);
    applyChatDefaultsMock.mockReturnValueOnce(fastDefaults.promise);

    let stalePolicyPromise!: ReturnType<typeof result.current.setDefaultModelPolicy>;
    let freshDefaultsPromise!: ReturnType<typeof result.current.applyChatDefaults>;
    act(() => {
      stalePolicyPromise = result.current.setDefaultModelPolicy({
        mode: "manual",
        defaultModel: { profileId: "default", model: "stale-model" },
      });
      freshDefaultsPromise = result.current.applyChatDefaults();
    });

    await act(async () => {
      fastDefaults.resolve({ ...baseStatus, activeModel: "fresh-default", reasoningEffort: "low" });
      expect((await freshDefaultsPromise)?.activeModel).toBe("fresh-default");
    });

    await act(async () => {
      slowPolicy.resolve({ ...baseStatus, activeModel: "stale-model", defaultModelMode: "manual" });
      expect(await stalePolicyPromise).toBeUndefined();
    });
    expect(result.current.settingsRuntime.status?.activeModel).toBe("fresh-default");

    const slowEffort = deferred<RuntimeStatusDto>();
    setDefaultReasoningEffortMock.mockReturnValueOnce(slowEffort.promise);
    let staleEffortPromise!: ReturnType<typeof result.current.setDefaultReasoningEffort>;
    act(() => {
      staleEffortPromise = result.current.setDefaultReasoningEffort("max");
      result.current.refreshRuntimeStatus();
    });

    await act(async () => {
      slowEffort.resolve({ ...baseStatus, defaultReasoningEffort: "max" });
      expect(await staleEffortPromise).toBeUndefined();
    });
    expect(result.current.settingsRuntime.status?.defaultReasoningEffort).toBe("high");
  });

  it("跨工作区与设置页串行化：setWorkspaceContentTrust、saveSecurityPolicy 与 refreshSecurityPolicy 严格排队且不以旧快照覆盖新信任态", async () => {
    const basePolicy = makePolicy();
    getRuntimeStatusMock.mockResolvedValue(makeStatus());
    getSecurityPolicyMock.mockResolvedValueOnce(basePolicy);
    getTerminalShellsMock.mockResolvedValue(makeShells());

    const { result } = renderHook(() => useRuntimeSettings({ isDesktop: true, onApiKeyReady: vi.fn() }));
    await act(async () => {
      await Promise.resolve();
      await Promise.resolve();
    });

    // 1. 聊天工作区发起 setWorkspaceContentTrust（挂起未返回），随后立刻切入设置页触发 refreshSecurityPolicy 与 saveSecurityPolicy。
    const trustDeferred = deferred<SecurityPolicyDto>();
    const saveDeferred = deferred<SecurityPolicyDto>();
    const refreshedPolicy: SecurityPolicyDto = {
      ...basePolicy,
      workspaceTrust: {
        "/repo/ext": { commandPrefixes: [], extraDirs: [], allowedTools: [], contentTrust: "trusted" },
      },
    };
    const savedPolicy: SecurityPolicyDto = {
      ...refreshedPolicy,
      defaultMode: "read_only",
    };

    setWorkspaceContentTrustMock.mockReturnValueOnce(trustDeferred.promise);
    getSecurityPolicyMock.mockResolvedValueOnce(refreshedPolicy);
    saveSecurityPolicyMock.mockReturnValueOnce(saveDeferred.promise);

    let trustPromise!: Promise<SecurityPolicyDto>;
    let savePromise!: Promise<void>;
    act(() => {
      trustPromise = result.current.handleSetWorkspaceContentTrust({
        workspaceRoot: "/repo/ext",
        decision: "trusted",
      });
      result.current.refreshSecurityPolicy();
      savePromise = result.current.settingsSecurity.onSavePolicy({
        defaultMode: "read_only",
        protectedPaths: basePolicy.protectedPaths,
      });
    });

    // 在 setWorkspaceContentTrust 尚未返回前，后续 refresh 与 save 均不得提前发出。
    expect(setWorkspaceContentTrustMock).toHaveBeenCalledTimes(1);
    expect(getSecurityPolicyMock).toHaveBeenCalledTimes(1);
    expect(saveSecurityPolicyMock).toHaveBeenCalledTimes(0);

    await act(async () => {
      trustDeferred.resolve(refreshedPolicy);
      await trustPromise;
    });
    expect(result.current.securityPolicy?.workspaceTrust["/repo/ext"]?.contentTrust).toBe("trusted");

    await act(async () => {
      await Promise.resolve();
      await Promise.resolve();
    });
    expect(getSecurityPolicyMock).toHaveBeenCalledTimes(2);
    expect(saveSecurityPolicyMock).toHaveBeenCalledTimes(1);

    await act(async () => {
      saveDeferred.resolve(savedPolicy);
      await savePromise;
    });

    expect(result.current.securityPolicy).toEqual(savedPolicy);

    // 2. 前序写操作失败不阻塞后续安全策略写入。
    setWorkspaceContentTrustMock.mockRejectedValueOnce(new Error("trust write failed"));
    const afterFailureSaved: SecurityPolicyDto = {
      ...savedPolicy,
      defaultMode: "full_auto",
    };
    saveSecurityPolicyMock.mockResolvedValueOnce(afterFailureSaved);

    await act(async () => {
      await expect(
        result.current.handleSetWorkspaceContentTrust({
          workspaceRoot: "/repo/ext",
          decision: "untrusted",
        }),
      ).rejects.toThrow("trust write failed");
      await result.current.settingsSecurity.onSavePolicy({
        defaultMode: "full_auto",
        protectedPaths: basePolicy.protectedPaths,
      });
    });
    expect(result.current.securityPolicy?.defaultMode).toBe("full_auto");
    expect(result.current.securityPolicy?.workspaceTrust["/repo/ext"]?.contentTrust).toBe("trusted");
  });
});
