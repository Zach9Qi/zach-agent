// 会话、压缩、回退、Trace 与流式事件 IPC DTO 类型门面（契约由 `bun run ipc:sync` 从 crates/runtime-dto 生成）。

import type { ToolCallStatusDto, TraceStepStatusDto } from "./ipc-chat.generated";

// 历史 Trace 投影中的单次工具调用终态；仅前端实时归并产生的 "running" 态定义在 src/types/ui-chat.ts（G-03 / ADR-0024 第 3 节）。
export type ToolCallStatus = Exclude<ToolCallStatusDto, "running">;

// 历史 Trace 投影中的单步终态；仅前端实时归并产生的 "running" 态定义在 src/types/ui-chat.ts（G-03 / ADR-0024 第 3 节）。
export type TraceStepStatus = Exclude<TraceStepStatusDto, "running">;

export type * from "./ipc-chat.generated";
