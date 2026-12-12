// 跨模块通用 IPC DTO 类型门面（契约由 `bun run ipc:sync` 从 crates/runtime-dto 生成）。

import type { PlatformDto } from "./ipc-common.generated";

export type Platform = PlatformDto;

export type * from "./ipc-common.generated";
