---
status: todo
updated: 2026-12-13
task: T-136
---

# T-136：运行时移除跨轮回注与单条消息 `[Image 1]` 精准水化

依据 [ADR-0031](../architecture/adr/0031-minimal-dedup-image-pipeline.md)；前置依赖 [T-133](T-133-ui-remove-cross-turn-refs-and-filename-labels.md) 与 [T-135](T-135-single-track-tool-images-and-timeline-view.md)。

## 目标

彻底清除后端跨轮引用回注逻辑，将 `ImageHydrationHook` 收敛为仅按单条 `Role::User` 消息内顺序从 `1` 起编 `[Image 1]` / `[Image 2]` 轻量文本锚点，保持同条消息多图指代精准且零跨轮负担。

## 范围

- 做：
  - `crates/runtime-dto/src/session.rs`：删除 `SendMessageInput.referenced_attachment_ids`（及序列化同步 `src/types/ipc-chat.generated.ts`）。
  - `crates/agent-core/src/ir/{mod.rs, image.rs}`：从 `ContentBlock::ImageRef` 移除 `reattached: bool`，同步更新 `build_user_message_with_attachment_records` 与核心测试字面量。
  - `crates/agent-runtime`：
    - 删除 `turn_runner.rs` 与 `turn_runner/prep.rs` 中的 `resolve_reattached_attachments`、回注检验与 `reattached` 分支；删除 `session_projection.rs` 中的 `!reattached` 过滤分支；
    - 更新 `image_hydration.rs`：`hydrate_user_message` 为当前用户消息内每张图片按出现顺序从 `1` 计数插入 `[Image 1]`、`[Image 2]`（每条新 `Role::User` 消息重新从 `1` 起算），彻底去除 `#{seq_no}`、`filename` 与 `Re-attached Image` 模板；继续保持非视觉模型（`supports_vision == Some(false)`）发送拦截与 `[Image 1 omitted: active model does not support vision]` / 缺失 `[Image 1: unavailable]` 降级。
  - `crates/context-manager/src/pipeline/summarize.rs`：移除摘要系统提示中关于跨轮 `#N` 回注与文件名保留的旧指令，并将 `format_message_for_transcript` 中 `[Image #{seq_no} | {filename}]` 收敛为按当前消息 1-based 输出 `[Image N]`。
  - 更新后端与服务层测试：`agent-core`、`agent-runtime`、`context-manager`、`storage-sqlite`（`storage_sqlite.rs` 移除 `reattached: false`）、三家 `provider-*`（`tests/encode.rs` 移除 `reattached: false`）、`runtime-dto`、`use-chat-stream-runner.test.tsx`（零 React JSX 组件修改）。
- 不做：
  - 不改 SQLite Schema、不改 `ContentBlock::ImageRef` 的 `attachment_id`/`seq_no`（由 T-137～T-138 收口）。

## 行为规格

1. **单条消息内局部 `[Image N]` 锚点**：
   - 给定多轮会话中包含第 1 轮（2 张图）与第 2 轮（1 张图）用户消息，当 `ImageHydrationHook` 水化模型请求时，那么第 1 轮输出 `[Image 1]`、`[Image 2]`，第 2 轮重新输出 `[Image 1]`（均无文件名、无 `#` 号、无跨轮累加）；`supports_vision == Some(false)` 与缺失原件按同编号输出确定性降级占位。
2. **发送契约移除跨轮引用**：
   - 给定前端发送含未声明字段 `referencedAttachmentIds` 的 JSON，当反序列化 `SendMessageInput`（`deny_unknown_fields`）时，那么直接拒绝未知字段；合法请求不再执行历史附件回注或跨轮计数重排。

## 验收项

| id | 描述 | 检查命令 |
|---|---|---|
| A1 | `agent-core`、`agent-runtime`、`context-manager`、`storage-sqlite` 与三家 `provider-*` 单测通过 | `cargo test -p agent-core -p agent-runtime -p context-manager -p storage-sqlite -p provider-anthropic -p provider-openai-chat -p provider-openai-responses` |
| A2 | `runtime-dto`、`bun run ipc:check`、前端单测/类型/lint 与全仓门禁通过 | `cargo test -p runtime-dto --features ts-export`; `bun run ipc:check`; `bun run test`; `bun run typecheck`; `python harness/bin/hx.py gate` |

## 设计要点

- 保留 `ImageHydrationHook` 对单条消息中任意连续或文本交错图片的顺序遍历计数，保证用户说“图 1 / 图 2”时与提示词 `[Image 1]` / `[Image 2]` 一一对应。

## 待澄清

无。
