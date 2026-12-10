import type { ProtocolKind, ProviderProfileDto } from "@/types/ipc-provider";

/** 协议类型的简短中文/英文展示名，供模型切换检索与服务商编辑弹窗共用。 */
export const PROTOCOL_SHORT_LABELS: Readonly<Record<ProtocolKind, string>> = {
  anthropic_messages: "Anthropic",
  openai_chat_completions: "OpenAI Chat",
  openai_responses: "OpenAI Responses",
};

export interface CombinedModelEntry {
  id: string;
  synced: boolean;
  custom: boolean;
}

/** 合并服务商的远端同步模型与手动自定义模型，保持 synced 优先的插入顺序并记录双来源标记。 */
export function combineModels(
  synced: readonly string[],
  custom: readonly string[],
): CombinedModelEntry[] {
  const map = new Map<string, CombinedModelEntry>();
  for (const id of synced) {
    map.set(id, { id, synced: true, custom: false });
  }
  for (const id of custom) {
    const existing = map.get(id);
    if (existing) {
      existing.custom = true;
    } else {
      map.set(id, { id, synced: false, custom: true });
    }
  }
  return [...map.values()];
}

/** 返回单个服务商下所有可用模型 ID（synced 优先、保序去重）。 */
export function profileAvailableModels(
  profile: Pick<ProviderProfileDto, "syncedModels" | "customModels">,
): string[] {
  return combineModels(profile.syncedModels, profile.customModels).map((entry) => entry.id);
}
