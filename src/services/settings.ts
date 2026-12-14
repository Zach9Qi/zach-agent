import { invoke } from "@tauri-apps/api/core";

import type {
  RevokeWorkspaceTrustInput,
  SaveSecurityPolicyInput,
  SecurityPolicyDto,
  SetWorkspaceContentTrustInput,
} from "@/types/ipc-policy";
import type {
  DeleteProviderProfileInput,
  RefreshProviderModelsInput,
  RuntimeStatusDto,
  SaveProviderProfileInput,
  SetActiveModelInput,
  SetCompactionSettingsInput,
  SetDefaultModelPolicyInput,
  SetDefaultReasoningEffortInput,
  SetMaxStepsInput,
  SetModelFavoriteInput,
  SetReasoningEffortInput,
  SyncProviderModelsInput,
  SyncProviderModelsResult,
  TestProviderModelInput,
  TestProviderModelResult,
} from "@/types/ipc-provider";
import type { SetTerminalShellInput, TerminalShellsDto } from "@/types/ipc-terminal";

import { normalizeIpcError, previewRuntimeUnavailableError } from "./ipc-error";
import { isTauriDesktop } from "./window";

export async function getRuntimeStatus(): Promise<RuntimeStatusDto> {
  try {
    return await invoke<RuntimeStatusDto>("get_runtime_status");
  } catch (error) {
    throw normalizeIpcError(error);
  }
}

export async function saveProviderProfile(
  input: SaveProviderProfileInput,
): Promise<RuntimeStatusDto> {
  if (!isTauriDesktop()) {
    throw previewRuntimeUnavailableError("保存连接配置与钥匙串密钥");
  }
  try {
    return await invoke<RuntimeStatusDto>("save_provider_profile", { input });
  } catch (error) {
    throw normalizeIpcError(error);
  }
}

export async function deleteProviderProfile(
  input: DeleteProviderProfileInput,
): Promise<RuntimeStatusDto> {
  if (!isTauriDesktop()) {
    throw previewRuntimeUnavailableError("删除连接配置");
  }
  try {
    return await invoke<RuntimeStatusDto>("delete_provider_profile", { input });
  } catch (error) {
    throw normalizeIpcError(error);
  }
}

export async function setActiveModel(input: SetActiveModelInput): Promise<RuntimeStatusDto> {
  if (!isTauriDesktop()) {
    throw previewRuntimeUnavailableError("切换激活模型");
  }
  try {
    return await invoke<RuntimeStatusDto>("set_active_model", { input });
  } catch (error) {
    throw normalizeIpcError(error);
  }
}

export async function setReasoningEffort(
  input: SetReasoningEffortInput,
): Promise<RuntimeStatusDto> {
  if (!isTauriDesktop()) {
    throw previewRuntimeUnavailableError("设置当前思考强度");
  }
  try {
    return await invoke<RuntimeStatusDto>("set_reasoning_effort", { input });
  } catch (error) {
    throw normalizeIpcError(error);
  }
}

export async function setDefaultModelPolicy(
  input: SetDefaultModelPolicyInput,
): Promise<RuntimeStatusDto> {
  if (!isTauriDesktop()) {
    throw previewRuntimeUnavailableError("设置默认模型策略");
  }
  try {
    return await invoke<RuntimeStatusDto>("set_default_model_policy", { input });
  } catch (error) {
    throw normalizeIpcError(error);
  }
}

export async function setDefaultReasoningEffort(
  input: SetDefaultReasoningEffortInput,
): Promise<RuntimeStatusDto> {
  if (!isTauriDesktop()) {
    throw previewRuntimeUnavailableError("设置默认思考等级");
  }
  try {
    return await invoke<RuntimeStatusDto>("set_default_reasoning_effort", { input });
  } catch (error) {
    throw normalizeIpcError(error);
  }
}

export async function applyChatDefaults(): Promise<RuntimeStatusDto> {
  if (!isTauriDesktop()) {
    throw previewRuntimeUnavailableError("套用默认模型与思考等级");
  }
  try {
    return await invoke<RuntimeStatusDto>("apply_chat_defaults");
  } catch (error) {
    throw normalizeIpcError(error);
  }
}

export async function setModelFavorite(input: SetModelFavoriteInput): Promise<RuntimeStatusDto> {
  if (!isTauriDesktop()) {
    throw previewRuntimeUnavailableError("收藏或取消收藏模型");
  }
  try {
    return await invoke<RuntimeStatusDto>("set_model_favorite", { input });
  } catch (error) {
    throw normalizeIpcError(error);
  }
}

export async function setMaxSteps(input: SetMaxStepsInput): Promise<RuntimeStatusDto> {
  if (!isTauriDesktop()) {
    throw previewRuntimeUnavailableError("设置单轮最大步数");
  }
  try {
    return await invoke<RuntimeStatusDto>("set_max_steps", { input });
  } catch (error) {
    throw normalizeIpcError(error);
  }
}

export async function setCompactionSettings(
  input: SetCompactionSettingsInput,
): Promise<RuntimeStatusDto> {
  if (!isTauriDesktop()) {
    throw previewRuntimeUnavailableError("设置上下文自动压缩参数");
  }
  try {
    return await invoke<RuntimeStatusDto>("set_compaction_settings", { input });
  } catch (error) {
    throw normalizeIpcError(error);
  }
}

export async function getTerminalShells(): Promise<TerminalShellsDto> {
  if (!isTauriDesktop()) {
    throw previewRuntimeUnavailableError("读取受控终端 shell 配置");
  }
  try {
    return await invoke<TerminalShellsDto>("get_terminal_shells");
  } catch (error) {
    throw normalizeIpcError(error);
  }
}

export async function setTerminalShell(input: SetTerminalShellInput): Promise<TerminalShellsDto> {
  if (!isTauriDesktop()) {
    throw previewRuntimeUnavailableError("设置受控终端 shell");
  }
  try {
    return await invoke<TerminalShellsDto>("set_terminal_shell", { input });
  } catch (error) {
    throw normalizeIpcError(error);
  }
}

export async function syncProviderModels(
  input: SyncProviderModelsInput,
): Promise<SyncProviderModelsResult> {
  if (!isTauriDesktop()) {
    throw previewRuntimeUnavailableError("同步远端模型列表");
  }
  try {
    return await invoke<SyncProviderModelsResult>("sync_provider_models", { input });
  } catch (error) {
    throw normalizeIpcError(error);
  }
}

export async function refreshProviderModels(
  input: RefreshProviderModelsInput,
): Promise<RuntimeStatusDto> {
  if (!isTauriDesktop()) {
    throw previewRuntimeUnavailableError("刷新远端模型列表");
  }
  try {
    return await invoke<RuntimeStatusDto>("refresh_provider_models", { input });
  } catch (error) {
    throw normalizeIpcError(error);
  }
}

export async function testProviderModel(
  input: TestProviderModelInput,
): Promise<TestProviderModelResult> {
  if (!isTauriDesktop()) {
    throw previewRuntimeUnavailableError("测试模型连通性");
  }
  try {
    return await invoke<TestProviderModelResult>("test_provider_model", { input });
  } catch (error) {
    throw normalizeIpcError(error);
  }
}

export async function getSecurityPolicy(): Promise<SecurityPolicyDto> {
  if (!isTauriDesktop()) {
    throw previewRuntimeUnavailableError("读取持久化安全策略");
  }
  try {
    return await invoke<SecurityPolicyDto>("get_security_policy");
  } catch (error) {
    throw normalizeIpcError(error);
  }
}

export async function saveSecurityPolicy(
  input: SaveSecurityPolicyInput,
): Promise<SecurityPolicyDto> {
  if (!isTauriDesktop()) {
    throw previewRuntimeUnavailableError("保存安全策略配置");
  }
  try {
    return await invoke<SecurityPolicyDto>("save_security_policy", { input });
  } catch (error) {
    throw normalizeIpcError(error);
  }
}

export async function revokeWorkspaceTrust(
  input: RevokeWorkspaceTrustInput,
): Promise<SecurityPolicyDto> {
  if (!isTauriDesktop()) {
    throw previewRuntimeUnavailableError("撤销工作区持久信任");
  }
  try {
    return await invoke<SecurityPolicyDto>("revoke_workspace_trust", { input });
  } catch (error) {
    throw normalizeIpcError(error);
  }
}

export async function setWorkspaceContentTrust(
  input: SetWorkspaceContentTrustInput,
): Promise<SecurityPolicyDto> {
  if (!isTauriDesktop()) {
    throw previewRuntimeUnavailableError("设置工作区内容信任");
  }
  try {
    return await invoke<SecurityPolicyDto>("set_workspace_content_trust", { input });
  } catch (error) {
    throw normalizeIpcError(error);
  }
}
