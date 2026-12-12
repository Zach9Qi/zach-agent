// Provider 连接配置、预设、模型目录元数据与运行时状态 IPC DTO 类型门面（契约由 `bun run ipc:sync` 从 crates/runtime-dto 生成）。

import type { ProviderPresetId } from "./ipc-provider.generated";

export type BuiltInProviderPresetId = Exclude<ProviderPresetId, "custom">;

export type * from "./ipc-provider.generated";
