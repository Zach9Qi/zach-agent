---
status: todo
updated: 2026-12-13
task: T-140
---

# T-140：运行时移除跨轮回注与单条消息局部编号精准水化

依据 [ADR-0031](../architecture/adr/0031-minimal-dedup-image-pipeline.md)；前置依赖 [T-137](T-137-ui-remove-cross-turn-refs-and-filename-labels.md) 与 [T-139](T-139-single-track-tool-images-and-timeline-view.md)。

## 目标

彻底清除后端跨轮引用回注逻辑，将 `ImageHydrationHook` 收敛为仅按单条 `Role::User` 消息内图片出现顺序从 `1` 起编 `[Image 1]` / `[Image 2]` 轻量锚点，保持同条消息多图精准指代且零跨轮负担。

## 范围

- 做：
  - `crates/runtime-dto/src/session.rs`：删除 `SendMessageInput.referenced_attachment_ids`，并执行 `bun run ipc:sync` 同步 `src/types/ipc-chat.generated.ts`。
  - `crates/agent-core/src/ir/{mod.rs, image.rs}`：从 `ContentBlock::ImageRef` 移除 `reattached: bool`，同步更新 `build_user_message_with_attachment_records` 与内核单测。
  - `crates/agent-runtime`：
    - 删除 `turn_runner.rs` 与 `turn_runner/prep.rs` 中的 `resolve_reattached_attachments`、回注校验与 `reattached` 分支；删除 `session_projection.rs` 中的 `!reattached` 过滤；
    - 更新 `image_hydration.rs`：`hydrate_user_message` 按每条用户消息局部从 `1` 计数插入 `[Image 1]`、`[Image 2]`（新消息重新从 `1` 开始），去除 `#{seq_no}`、`filename` 与 `Re-attached Image` 模板；保留 `supports_vision == Some(false)` 阻断及 `[Image 1 omitted: active model does not support vision]` / 缺失 `[Image 1: unavailable]` 降级。
  - `crates/context-manager/src/pipeline/summarize.rs`：移除摘要系统提示中关于跨轮 `#N` 回注与文件名保留的旧指令，并将 `format_message_for_transcript` 中 `[Image #{seq_no} | {filename}]` 收敛为按当前消息 1-based 输出 `[Image N]`。
  - 同步更新测试字面量：`storage-sqlite`、三家 `provider-*`、`agent-runtime`、`context-manager`、`runtime-dto` 与 `use-chat-stream-runner.test.tsx`（零 React JSX 组件修改）。
- 不做：
  - 不改 SQLite Schema v12 表列、`ContentBlock::ImageRef` 的 `attachment_id`/`seq_no`/`filename` 或 `get_attachment_data`（由 `T-141`～`T-142` 收口）。

## 行为规格

1. **单条消息内局部 `[Image N]` 锚点**：
   - 给定多轮会话中第 1 轮（2 张图）与第 2 轮（1 张图）用户消息，当 `ImageHydrationHook` 水化模型请求时，第 1 轮依次输出 `[Image 1]`、`[Image 2]`，第 2 轮重新输出 `[Image 1]`（无 `#` 号、无文件名、无跨轮累加）；`supports_vision == Some(false)` 与缺失原件按同编号输出占位文本。
2. **发送契约严格拒绝 `referencedAttachmentIds`**：
   - 给定发送 JSON 携带已删除字段 `referencedAttachmentIds`，`SendMessageInput`（`deny_unknown_fields`）拒绝反序列化；合法请求不再执行跨轮回注。

## 验收项

| id | 描述 | 检查命令 |
|---|---|---|
| A1 | `agent-core`、`storage-sqlite`、三家 `provider-*`、`agent-runtime`（单条消息 1-based 重置、非视觉降级与无回注）与 `context-manager` 通过 | `cargo test -p agent-core -p storage-sqlite -p provider-anthropic -p provider-openai-chat -p provider-openai-responses -p agent-runtime -p context-manager` |
| A2 | `runtime-dto --features ts-export`、`bun run ipc:check`、前端单测/类型与全仓门禁通过 | `cargo test -p runtime-dto --features ts-export`; `bun run ipc:check`; `bun run test`; `bun run typecheck`; `python harness/bin/hx.py gate` |

## 设计要点

- 保留 `ImageHydrationHook` 对单条 `Role::User` 消息内文本与多张图片交错位置的顺序编号，使用户在消息里指代“图 1 / 图 2”时与模型看到的 `[Image 1]` / `[Image 2]` 精确对应。

## 待澄清

无。
