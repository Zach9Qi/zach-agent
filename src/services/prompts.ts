import { invoke } from "@tauri-apps/api/core";
import { getCurrentWebview } from "@tauri-apps/api/webview";
import { open } from "@tauri-apps/plugin-dialog";

import type { SessionSummaryDto } from "@/types/ipc-chat";
import type {
  EffectivePromptPreviewDto,
  GetEffectivePromptPreviewInput,
  GetPromptAssetsSnapshotInput,
  ImportSkillDirectoryInput,
  ImportSkillDirectoryResultDto,
  ListPresetsResultDto,
  OpenPromptAssetsDirInput,
  PromptAssetDeleteInput,
  PromptAssetSaveInput,
  PromptAssetsSnapshotDto,
  PromptSettingsDto,
  SetSessionPresetInput,
  UpdatePromptSettingsInput,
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

export async function getPromptAssetsSnapshot(
  input: GetPromptAssetsSnapshotInput = {},
): Promise<PromptAssetsSnapshotDto> {
  if (!isTauriDesktop()) {
    throw previewRuntimeUnavailableError("读取提示词与技能资产");
  }
  try {
    return await invoke<PromptAssetsSnapshotDto>("get_prompt_assets_snapshot", { input });
  } catch (error) {
    throw normalizeIpcError(error);
  }
}

export async function savePromptAsset(
  input: PromptAssetSaveInput,
): Promise<PromptAssetsSnapshotDto> {
  if (!isTauriDesktop()) {
    throw previewRuntimeUnavailableError("保存提示词资产");
  }
  try {
    return await invoke<PromptAssetsSnapshotDto>("save_prompt_asset", { input });
  } catch (error) {
    throw normalizeIpcError(error);
  }
}

export async function deletePromptAsset(
  input: PromptAssetDeleteInput,
): Promise<PromptAssetsSnapshotDto> {
  if (!isTauriDesktop()) {
    throw previewRuntimeUnavailableError("删除提示词资产");
  }
  try {
    return await invoke<PromptAssetsSnapshotDto>("delete_prompt_asset", { input });
  } catch (error) {
    throw normalizeIpcError(error);
  }
}

export async function importSkillDirectory(
  input: ImportSkillDirectoryInput,
): Promise<ImportSkillDirectoryResultDto> {
  if (!isTauriDesktop()) {
    throw previewRuntimeUnavailableError("导入本地技能目录");
  }
  try {
    return await invoke<ImportSkillDirectoryResultDto>("import_skill_directory", { input });
  } catch (error) {
    throw normalizeIpcError(error);
  }
}

export async function updatePromptSettings(
  input: UpdatePromptSettingsInput,
): Promise<PromptSettingsDto> {
  if (!isTauriDesktop()) {
    throw previewRuntimeUnavailableError("更新提示词与指令设置");
  }
  try {
    return await invoke<PromptSettingsDto>("update_prompt_settings", { input });
  } catch (error) {
    throw normalizeIpcError(error);
  }
}

export async function openPromptAssetsDir(input: OpenPromptAssetsDirInput): Promise<void> {
  if (!isTauriDesktop()) {
    throw previewRuntimeUnavailableError("打开提示词资产目录");
  }
  try {
    await invoke("open_prompt_assets_dir", { input });
  } catch (error) {
    throw normalizeIpcError(error);
  }
}

export type SkillDirectoryDropEvent =
  | { kind: "enter" }
  | { kind: "leave" }
  | { kind: "drop"; paths: readonly string[] };

/** 选择本地技能文件夹路径；非桌面预览环境返回 null。 */
export async function pickSkillDirectory(): Promise<string | null> {
  if (!isTauriDesktop()) {
    return null;
  }
  try {
    const selected = await open({
      directory: true,
      multiple: false,
      title: "选择要导入的技能目录",
    });
    if (typeof selected === "string" && selected.length > 0) {
      return selected;
    }
    if (Array.isArray(selected) && typeof selected[0] === "string" && selected[0].length > 0) {
      return selected[0];
    }
    return null;
  } catch (error) {
    throw normalizeIpcError(error);
  }
}

/** 监听桌面窗口原生拖放事件（ADR-0031 路径，仅在 services 层调用 onDragDropEvent）。 */
export async function watchSkillDirectoryDrops(options: {
  onEvent: (event: SkillDirectoryDropEvent) => void;
  signal?: AbortSignal;
}): Promise<void> {
  if (!isTauriDesktop() || options.signal?.aborted) return;

  let unlisten: (() => void) | null = null;
  let closed = false;
  const cleanup = () => {
    if (closed) return;
    closed = true;
    options.signal?.removeEventListener("abort", cleanup);
    const fn = unlisten;
    unlisten = null;
    if (fn) {
      void Promise.resolve(fn()).catch(() => undefined);
    }
  };
  options.signal?.addEventListener("abort", cleanup, { once: true });

  try {
    const registered = await getCurrentWebview().onDragDropEvent((event) => {
      if (closed) return;
      if (event.payload.type === "enter") {
        options.onEvent({ kind: "enter" });
      } else if (event.payload.type === "leave") {
        options.onEvent({ kind: "leave" });
      } else if (event.payload.type === "drop") {
        options.onEvent({ kind: "drop", paths: event.payload.paths });
      }
    });
    if (closed || options.signal?.aborted) {
      closed = true;
      options.signal?.removeEventListener("abort", cleanup);
      await Promise.resolve(registered()).catch(() => undefined);
      return;
    }
    unlisten = registered;
  } catch (error) {
    cleanup();
    throw normalizeIpcError(error);
  }
}
