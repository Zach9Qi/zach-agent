import { invoke } from "@tauri-apps/api/core";

import type { SessionSummaryDto } from "@/types/ipc-chat";
import type {
  EffectivePromptPreviewDto,
  GetEffectivePromptPreviewInput,
  ListPresetsResultDto,
  SetSessionPresetInput,
} from "@/types/ipc-prompts";

import { normalizeIpcError, previewRuntimeUnavailableError } from "./ipc-error";
import { isTauriDesktop } from "./window";

export async function listPresets(): Promise<ListPresetsResultDto> {
  try {
    return await invoke<ListPresetsResultDto>("list_presets");
  } catch (error) {
    throw normalizeIpcError(error);
  }
}

export async function setSessionPreset(
  input: SetSessionPresetInput,
): Promise<SessionSummaryDto> {
  if (!isTauriDesktop()) {
    throw previewRuntimeUnavailableError("切换会话角色预设");
  }
  try {
    return await invoke<SessionSummaryDto>("set_session_preset", { input });
  } catch (error) {
    throw normalizeIpcError(error);
  }
}

export async function getEffectivePromptPreview(
  input: GetEffectivePromptPreviewInput = {},
): Promise<EffectivePromptPreviewDto> {
  if (!isTauriDesktop()) {
    throw previewRuntimeUnavailableError("查看生效提示词与诊断");
  }
  try {
    return await invoke<EffectivePromptPreviewDto>("get_effective_prompt_preview", { input });
  } catch (error) {
    throw normalizeIpcError(error);
  }
}
