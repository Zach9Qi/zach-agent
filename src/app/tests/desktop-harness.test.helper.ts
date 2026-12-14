import { act } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { vi } from "vitest";

// eslint-disable-next-line boundaries/dependencies -- 测试辅助模块（非生产代码）复用服务商预设测试夹具单源
import PROVIDER_PRESETS from "@/test/fixtures/provider-presets.json";
import {
  createTauriMockCore,
  DEFAULT_DENIED_PATTERNS as CORE_DEFAULT_DENIED_PATTERNS,
  makeDefaultStatus as coreMakeDefaultStatus,
  makeDefaultTerminalShells as coreMakeDefaultTerminalShells,
  UNIVERSAL_EFFORTS as CORE_UNIVERSAL_EFFORTS,
  type TauriEventPluginInternals,
  type TauriInternalsBridge,
// eslint-disable-next-line boundaries/dependencies -- 测试辅助模块（非生产代码）复用 src/test 共享 Tauri Mock 内核
} from "@/test/tauri-mock-core";
import type {
  CancelRunInput,
  ChatMessageDto,
  ChatStreamEnvelope,
  CompactSessionInput,
  CompactSessionResultDto,
  ContextStatusDto,
  RenameSessionInput,
  ResolveApprovalInput,
  RewindPreviewDto,
  RewindSessionInput,
  SendMessageInput,
  SessionCompactionDto,
  SessionDetailDto,
  SessionIdInput,
  SessionSummaryDto,
  SetSessionWorkspaceInput,
  StartRunAck,
} from "@/types/ipc-chat";
import type { IpcError, Platform } from "@/types/ipc-common";
import type {
  SaveSecurityPolicyInput,
  SecurityPolicyDto,
  SetWorkspaceContentTrustInput,
} from "@/types/ipc-policy";
import type {
  DeleteProviderProfileInput,
  ProviderPresetDto,
  ReasoningEffort,
  RefreshProviderModelsInput,
  RuntimeStatusDto,
  SaveProviderProfileInput,
  SetActiveModelInput,
  SetMaxStepsInput,
  SetModelFavoriteInput,
  SetReasoningEffortInput,
  SyncProviderModelsInput,
  TestProviderModelInput,
} from "@/types/ipc-provider";
import type {
  SetTerminalShellInput,
  TerminalRegistryEvent,
  TerminalSessionDto,
  TerminalShellsDto,
} from "@/types/ipc-terminal";

export type TauriTestWindow = Omit<Window, "__TAURI_EVENT_PLUGIN_INTERNALS__"> & {
  isTauri?: boolean;
  __TAURI_INTERNALS__?: TauriInternalsBridge;
  __TAURI_EVENT_PLUGIN_INTERNALS__?: TauriEventPluginInternals;
};

type InvokeFn = (cmd: string, args?: Record<string, unknown>) => Promise<unknown>;

interface DeferredDetailRequest {
  sessionId: string;
  resolve: () => void;
}

interface DeferredRefreshRequest {
  profileId: string;
  resolve: (models?: string[], overrideName?: string) => void;
  reject: (error: IpcError) => void;
}

export interface DesktopTestHarness {
  invoke: ReturnType<typeof vi.fn<InvokeFn>>;
  channels: Map<string, string>;
  messagesBySession: Map<string, ChatMessageDto[]>;
  emit: (runId: string, envelope: ChatStreamEnvelope) => void;
  emitTerminalData: (terminalId: string, data: string) => void;
  emitTerminalExited: (terminalId: string, exitCode: number) => void;
  emitTerminalRegistryEvent: (event: TerminalRegistryEvent) => void;
  setStatus: (status: RuntimeStatusDto) => void;
  sendInputs: SendMessageInput[];
  cancelInputs: CancelRunInput[];
  saveProfileInputs: SaveProviderProfileInput[];
  deleteProfileInputs: DeleteProviderProfileInput[];
  setActiveModelInputs: SetActiveModelInput[];
  setEffortInputs: SetReasoningEffortInput[];
  setFavoriteInputs: SetModelFavoriteInput[];
  setMaxStepsInputs: SetMaxStepsInput[];
  setTerminalShellInputs: SetTerminalShellInput[];
  syncModelsInputs: SyncProviderModelsInput[];
  refreshModelsInputs: RefreshProviderModelsInput[];
  testModelInputs: TestProviderModelInput[];
  testModelLatencyMs?: number | undefined;
  failNextTestModel?: IpcError | undefined;
  savePolicyInputs: SaveSecurityPolicyInput[];
  setContentTrustInputs: SetWorkspaceContentTrustInput[];
  renameInputs: RenameSessionInput[];
  deleteInputs: SessionIdInput[];
  workspaceInputs: SetSessionWorkspaceInput[];
  resolveApprovalInputs: ResolveApprovalInput[];
  previewRewindInputs: RewindSessionInput[];
  rewindSessionInputs: RewindSessionInput[];
  compactSessionInputs: CompactSessionInput[];
  nextCompactResult?: CompactSessionResultDto | undefined;
  failNextCompactSession?: IpcError | undefined;
  deferNextCompact?: boolean | undefined;
  resolveDeferredCompact?: ((result: CompactSessionResultDto) => void) | undefined;
  rejectDeferredCompact?: ((error: IpcError) => void) | undefined;
  rewindPreviews?: Record<string, Partial<RewindPreviewDto>> | undefined;
  failNextPreviewRewind?: IpcError | undefined;
  failNextRewindSession?: IpcError | undefined;
  deferNextPreviewRewind?: boolean | undefined;
  resolveDeferredPreviewRewind?: (() => void) | undefined;
  rejectDeferredPreviewRewind?: ((error: IpcError) => void) | undefined;
  dialogPaths: Array<string | null>;
  resolveApprovalQueue: Array<{ resolved?: boolean; error?: IpcError }>;
  syncModelsResult?: string[] | undefined;
  refreshModelsResult?: string[] | undefined;
  failNextRefresh?: IpcError | undefined;
  deferRefresh?: boolean | undefined;
  deferredRefreshes: DeferredRefreshRequest[];
  failNextSend?: { code: string; message: string; retryable: boolean } | undefined;
  failNextSave?: { code: string; message: string; retryable: boolean } | undefined;
  failRuntimeStatus?: IpcError | undefined;
  failSecurityPolicy?: IpcError | undefined;
  failTerminalShells?: IpcError | undefined;
  failNextSetTerminalShell?: IpcError | undefined;
  failNextListSessions?: IpcError | undefined;
  failNextDetail?: IpcError | undefined;
  failNextDelete?: IpcError | undefined;
  failNextWorkspace?: IpcError | undefined;
  failNextDialogOpen?: IpcError | undefined;
  deferNextSend?: boolean | undefined;
  resolveDeferredSend?: (() => void) | undefined;
  deferDetailFor?: Set<string> | undefined;
  deferredDetails: DeferredDetailRequest[];
  resolveDeferredList?: (() => void) | undefined;
  resolveDeferredSecurityPolicy?: (() => void) | undefined;
  deferNextContentTrust?: boolean | undefined;
  resolveDeferredContentTrust?: (() => void) | undefined;
}

export const DEFAULT_DENIED_PATTERNS: string[] = [...CORE_DEFAULT_DENIED_PATTERNS];

export const UNIVERSAL_EFFORTS: ReasoningEffort[] = [...CORE_UNIVERSAL_EFFORTS];

export const TEST_PROVIDER_PRESETS: ProviderPresetDto[] =
  PROVIDER_PRESETS as ProviderPresetDto[];

export function makeDefaultStatus(platform: Platform, apiKeyConfigured: boolean): RuntimeStatusDto {
  return coreMakeDefaultStatus({
    platform,
    providerPresets: TEST_PROVIDER_PRESETS,
    apiKeyConfigured,
  });
}

export function makeDefaultTerminalShells(platform: Platform): TerminalShellsDto {
  return coreMakeDefaultTerminalShells(platform);
}

export function setupDesktopMock(options?: {
  platform?: Platform;
  apiKeyConfigured?: boolean;
  initialStatus?: RuntimeStatusDto;
  initialPolicy?: SecurityPolicyDto;
  initialTerminalShells?: TerminalShellsDto;
  initialSessions?: SessionSummaryDto[];
  initialMessages?: Record<string, ChatMessageDto[]>;
  initialCompactions?: Record<string, SessionCompactionDto[]>;
  initialContextStatus?: Record<string, ContextStatusDto>;
  initialTerminals?: TerminalSessionDto[];
  initialTerminalReplay?: Record<string, string>;
  terminalCreateError?: IpcError;
  deferInitialList?: boolean;
  deferSecurityPolicy?: boolean;
  failRuntimeStatus?: IpcError;
  failSecurityPolicy?: IpcError;
  failTerminalShells?: IpcError;
  failNextListSessions?: IpcError;
  failNextDetail?: IpcError;
}): DesktopTestHarness {
  const sendInputs: SendMessageInput[] = [];
  const cancelInputs: CancelRunInput[] = [];
  const saveProfileInputs: SaveProviderProfileInput[] = [];
  const deleteProfileInputs: DeleteProviderProfileInput[] = [];
  const setActiveModelInputs: SetActiveModelInput[] = [];
  const setEffortInputs: SetReasoningEffortInput[] = [];
  const setFavoriteInputs: SetModelFavoriteInput[] = [];
  const setMaxStepsInputs: SetMaxStepsInput[] = [];
  const setTerminalShellInputs: SetTerminalShellInput[] = [];
  const syncModelsInputs: SyncProviderModelsInput[] = [];
  const refreshModelsInputs: RefreshProviderModelsInput[] = [];
  const testModelInputs: TestProviderModelInput[] = [];
  const savePolicyInputs: SaveSecurityPolicyInput[] = [];
  const setContentTrustInputs: SetWorkspaceContentTrustInput[] = [];
  const renameInputs: RenameSessionInput[] = [];
  const deleteInputs: SessionIdInput[] = [];
  const workspaceInputs: SetSessionWorkspaceInput[] = [];
  const resolveApprovalInputs: ResolveApprovalInput[] = [];
  const previewRewindInputs: RewindSessionInput[] = [];
  const rewindSessionInputs: RewindSessionInput[] = [];
  const compactSessionInputs: CompactSessionInput[] = [];
  const deferredDetails: DeferredDetailRequest[] = [];
  const deferredRefreshes: DeferredRefreshRequest[] = [];
  let deferFirstList = Boolean(options?.deferInitialList);
  let deferFirstSecurityPolicy = Boolean(options?.deferSecurityPolicy);

  const takeError = <T>(get: () => T | undefined, clear: () => void): T | undefined => {
    const err = get();
    if (err !== undefined) clear();
    return err;
  };

  const core = createTauriMockCore({
    providerPresets: TEST_PROVIDER_PRESETS,
    platform: options?.platform ?? "windows",
    apiKeyConfigured: options?.apiKeyConfigured ?? true,
    ...(options?.initialStatus ? { initialStatus: options.initialStatus } : {}),
    ...(options?.initialPolicy ? { securityPolicy: options.initialPolicy } : {}),
    ...(options?.initialTerminalShells ? { terminalShells: options.initialTerminalShells } : {}),
    ...(options?.initialSessions ? { initialSessions: options.initialSessions } : {}),
    ...(options?.initialMessages ? { initialMessages: options.initialMessages } : {}),
    ...(options?.initialCompactions ? { initialCompactions: options.initialCompactions } : {}),
    ...(options?.initialContextStatus
      ? { initialContextStatus: options.initialContextStatus }
      : {}),
    ...(options?.initialTerminals ? { initialTerminals: options.initialTerminals } : {}),
    ...(options?.initialTerminalReplay
      ? { initialTerminalReplay: options.initialTerminalReplay }
      : {}),
    ...(options?.terminalCreateError ? { terminalCreateError: options.terminalCreateError } : {}),
    streamMode: "manual",
    unknownCommandBehavior: "resolve-undefined",
    normalizeAssistantStatusOnDetail: true,
    defaultTestModelLatencyMs: 142,
    onDeliverPacket: (deliver) => {
      act(deliver);
    },
    hooks: {
      beforeInvoke(cmd, args) {
        switch (cmd) {
          case "get_runtime_status":
            return harness.failRuntimeStatus ? Promise.reject(harness.failRuntimeStatus) : undefined;
          case "get_security_policy":
            if (harness.failSecurityPolicy) {
              return Promise.reject(harness.failSecurityPolicy);
            }
            if (deferFirstSecurityPolicy) {
              deferFirstSecurityPolicy = false;
              return new Promise<SecurityPolicyDto>((resolve, reject) => {
                harness.resolveDeferredSecurityPolicy = () => {
                  harness.resolveDeferredSecurityPolicy = undefined;
                  void core
                    .invoke("get_security_policy")
                    .then((res) => resolve(res as SecurityPolicyDto), reject);
                };
              });
            }
            return undefined;
          case "get_terminal_shells":
            return harness.failTerminalShells ? Promise.reject(harness.failTerminalShells) : undefined;
          case "list_sessions": {
            const err = takeError(() => harness.failNextListSessions, () => {
              harness.failNextListSessions = undefined;
            });
            return err ? Promise.reject(err) : undefined;
          }
          case "get_session_detail": {
            const err = takeError(() => harness.failNextDetail, () => {
              harness.failNextDetail = undefined;
            });
            return err ? Promise.reject(err) : undefined;
          }
          case "plugin:dialog|open": {
            const err = takeError(() => harness.failNextDialogOpen, () => {
              harness.failNextDialogOpen = undefined;
            });
            return err ? Promise.reject(err) : undefined;
          }
          case "save_security_policy":
            savePolicyInputs.push(args.input as SaveSecurityPolicyInput);
            return undefined;
          case "set_workspace_content_trust":
            setContentTrustInputs.push(args.input as SetWorkspaceContentTrustInput);
            if (harness.deferNextContentTrust) {
              harness.deferNextContentTrust = false;
              return new Promise<SecurityPolicyDto>((resolve, reject) => {
                harness.resolveDeferredContentTrust = () => {
                  harness.resolveDeferredContentTrust = undefined;
                  void core
                    .invoke("set_workspace_content_trust", args)
                    .then((res) => resolve(res as SecurityPolicyDto), reject);
                };
              });
            }
            return undefined;
          case "rename_session":
            renameInputs.push(args.input as RenameSessionInput);
            return undefined;
          case "delete_session": {
            deleteInputs.push(args.input as SessionIdInput);
            const err = takeError(() => harness.failNextDelete, () => {
              harness.failNextDelete = undefined;
            });
            return err ? Promise.reject(err) : undefined;
          }
          case "set_session_workspace": {
            workspaceInputs.push(args.input as SetSessionWorkspaceInput);
            const err = takeError(() => harness.failNextWorkspace, () => {
              harness.failNextWorkspace = undefined;
            });
            return err ? Promise.reject(err) : undefined;
          }
          case "resolve_approval":
            resolveApprovalInputs.push(args.input as ResolveApprovalInput);
            return undefined;
          case "save_provider_profile": {
            saveProfileInputs.push(args.input as SaveProviderProfileInput);
            const err = takeError(() => harness.failNextSave, () => {
              harness.failNextSave = undefined;
            });
            return err ? Promise.reject(err) : undefined;
          }
          case "delete_provider_profile":
            deleteProfileInputs.push(args.input as DeleteProviderProfileInput);
            return undefined;
          case "set_active_model":
            setActiveModelInputs.push(args.input as SetActiveModelInput);
            return undefined;
          case "set_model_favorite":
            setFavoriteInputs.push(args.input as SetModelFavoriteInput);
            return undefined;
          case "set_reasoning_effort":
            setEffortInputs.push(args.input as SetReasoningEffortInput);
            return undefined;
          case "set_max_steps":
            setMaxStepsInputs.push(args.input as SetMaxStepsInput);
            return undefined;
          case "set_terminal_shell": {
            setTerminalShellInputs.push(args.input as SetTerminalShellInput);
            const err = takeError(() => harness.failNextSetTerminalShell, () => {
              harness.failNextSetTerminalShell = undefined;
            });
            return err ? Promise.reject(err) : undefined;
          }
          case "sync_provider_models":
            syncModelsInputs.push(args.input as SyncProviderModelsInput);
            return undefined;
          case "refresh_provider_models": {
            refreshModelsInputs.push(args.input as RefreshProviderModelsInput);
            if (!harness.deferRefresh) {
              const err = takeError(() => harness.failNextRefresh, () => {
                harness.failNextRefresh = undefined;
              });
              if (err) return Promise.reject(err);
            }
            return undefined;
          }
          case "test_provider_model": {
            testModelInputs.push(args.input as TestProviderModelInput);
            const err = takeError(() => harness.failNextTestModel, () => {
              harness.failNextTestModel = undefined;
            });
            return err ? Promise.reject(err) : undefined;
          }
          case "send_message": {
            sendInputs.push(args.input as SendMessageInput);
            const err = takeError(() => harness.failNextSend, () => {
              harness.failNextSend = undefined;
            });
            return err ? Promise.reject(err) : undefined;
          }
          case "cancel_run":
            cancelInputs.push(args.input as CancelRunInput);
            return undefined;
          case "preview_rewind": {
            previewRewindInputs.push(args.input as RewindSessionInput);
            const err = takeError(() => harness.failNextPreviewRewind, () => {
              harness.failNextPreviewRewind = undefined;
            });
            return err ? Promise.reject(err) : undefined;
          }
          case "rewind_session": {
            rewindSessionInputs.push(args.input as RewindSessionInput);
            const err = takeError(() => harness.failNextRewindSession, () => {
              harness.failNextRewindSession = undefined;
            });
            return err ? Promise.reject(err) : undefined;
          }
          case "compact_session": {
            compactSessionInputs.push(args.input as CompactSessionInput);
            if (harness.deferNextCompact) {
              harness.deferNextCompact = false;
              return new Promise<CompactSessionResultDto>((resolve, reject) => {
                harness.resolveDeferredCompact = (result) => {
                  harness.resolveDeferredCompact = undefined;
                  harness.rejectDeferredCompact = undefined;
                  resolve(result);
                };
                harness.rejectDeferredCompact = (error) => {
                  harness.resolveDeferredCompact = undefined;
                  harness.rejectDeferredCompact = undefined;
                  reject(error);
                };
              });
            }
            const err = takeError(() => harness.failNextCompactSession, () => {
              harness.failNextCompactSession = undefined;
            });
            if (err) return Promise.reject(err);
            const custom = harness.nextCompactResult;
            if (custom) {
              harness.nextCompactResult = undefined;
              return Promise.resolve(custom);
            }
            return undefined;
          }
          default:
            return undefined;
        }
      },
      interceptListSessions() {
        if (!deferFirstList) return undefined;
        deferFirstList = false;
        return new Promise<SessionSummaryDto[]>((resolve) => {
          harness.resolveDeferredList = () => {
            harness.resolveDeferredList = undefined;
            void core.invoke("list_sessions").then((res) => resolve(res as SessionSummaryDto[]));
          };
        });
      },
      interceptGetSessionDetail(sessionId, snapshot) {
        if (!harness.deferDetailFor?.has(sessionId)) return undefined;
        return new Promise<SessionDetailDto>((resolve) => {
          deferredDetails.push({
            sessionId,
            resolve: () => resolve(snapshot),
          });
        });
      },
      interceptRefreshModels(profileId) {
        if (!harness.deferRefresh) return undefined;
        return new Promise<RuntimeStatusDto>((resolve, reject) => {
          deferredRefreshes.push({
            profileId,
            resolve: (models, overrideName) => {
              resolve(
                core.applyRefreshedModels(
                  profileId,
                  models ?? harness.refreshModelsResult ?? ["claude-sonnet-4-5", "claude-opus-4-1"],
                  overrideName,
                ),
              );
            },
            reject: (error) => reject(error),
          });
        });
      },
      interceptSendMessage(ack) {
        if (!harness.deferNextSend) return undefined;
        harness.deferNextSend = false;
        return new Promise<StartRunAck>((resolve) => {
          harness.resolveDeferredSend = () => {
            harness.resolveDeferredSend = undefined;
            resolve(ack);
          };
        });
      },
      interceptPreviewRewind(preview) {
        if (!harness.deferNextPreviewRewind) return undefined;
        harness.deferNextPreviewRewind = false;
        return new Promise<RewindPreviewDto>((resolve, reject) => {
          harness.resolveDeferredPreviewRewind = () => {
            harness.resolveDeferredPreviewRewind = undefined;
            harness.rejectDeferredPreviewRewind = undefined;
            resolve(preview);
          };
          harness.rejectDeferredPreviewRewind = (error) => {
            harness.resolveDeferredPreviewRewind = undefined;
            harness.rejectDeferredPreviewRewind = undefined;
            reject(error);
          };
        });
      },
      getDynamicSyncModelsResult: () => harness.syncModelsResult,
      getDynamicRefreshModelsResult: () => harness.refreshModelsResult,
      getDynamicTestModelLatencyMs: () => harness.testModelLatencyMs,
      getDynamicRewindPreviews: () => harness.rewindPreviews,
    },
  });

  const invoke = vi.fn<InvokeFn>((cmd, args) => core.invoke(cmd, args));

  const harness: DesktopTestHarness = {
    invoke,
    channels: core.channels,
    messagesBySession: core.messagesBySession,
    sendInputs,
    cancelInputs,
    saveProfileInputs,
    deleteProfileInputs,
    setActiveModelInputs,
    setEffortInputs,
    setFavoriteInputs,
    setMaxStepsInputs,
    setTerminalShellInputs,
    syncModelsInputs,
    refreshModelsInputs,
    testModelInputs,
    savePolicyInputs,
    setContentTrustInputs,
    renameInputs,
    deleteInputs,
    workspaceInputs,
    resolveApprovalInputs,
    previewRewindInputs,
    rewindSessionInputs,
    compactSessionInputs,
    dialogPaths: core.dialogPaths,
    resolveApprovalQueue: core.resolveApprovalOutcomes,
    deferredDetails,
    deferredRefreshes,
    failRuntimeStatus: options?.failRuntimeStatus,
    failSecurityPolicy: options?.failSecurityPolicy,
    failTerminalShells: options?.failTerminalShells,
    failNextListSessions: options?.failNextListSessions,
    failNextDetail: options?.failNextDetail,
    setStatus: (next) => core.setStatus(next),
    emit: (runId, envelope) => core.emit(runId, envelope),
    emitTerminalData: (terminalId, data) => core.emitTerminalData(terminalId, data),
    emitTerminalExited: (terminalId, exitCode) => core.emitTerminalExited(terminalId, exitCode),
    emitTerminalRegistryEvent: (event) => core.emitTerminalRegistryEvent(event),
  };

  const win = window as TauriTestWindow;
  win.isTauri = true;
  win.__TAURI_INTERNALS__ = core.createInternals(harness.invoke);
  win.__TAURI_EVENT_PLUGIN_INTERNALS__ = core.createEventPluginInternals();

  return harness;
}

export function resetDesktopTestEnv(): void {
  const win = window as TauriTestWindow;
  delete win.isTauri;
  delete win.__TAURI_INTERNALS__;
  delete win.__TAURI_EVENT_PLUGIN_INTERNALS__;
  window.localStorage.clear();
  delete document.documentElement.dataset.theme;
  window.history.replaceState(null, "", "/");
}

/** 单次 click + paste 填入文本，保留真实焦点与可用态检查，避免逐字符重渲染整棵 App 树与默认 setTimeout 空等。 */
export async function pasteInto(
  element: Element,
  value: string,
  user: ReturnType<typeof userEvent.setup> = userEvent.setup({ delay: null }),
): Promise<void> {
  await user.click(element);
  if (value) {
    await user.paste(value);
  }
}

/** 填入文本并触发真实 Enter 键提交（用于对话输入舱发送测试）。 */
export async function submitText(
  element: Element,
  value: string,
  user: ReturnType<typeof userEvent.setup> = userEvent.setup({ delay: null }),
): Promise<void> {
  await user.click(element);
  if (value) {
    await user.paste(value);
  }
  await user.keyboard("{Enter}");
}
