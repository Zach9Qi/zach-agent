---
status: todo
updated: 2026-12-13
task: T-138
---

# T-138：`attachment://` 受控协议、原生拖放与 `read_image_files` 替换

依据 [ADR-0031](../architecture/adr/0031-minimal-dedup-image-pipeline.md)、[ADR-0010](../architecture/adr/0010-tauri-ipc-streaming-and-window-shell.md) 与 [ADR-0024](../architecture/adr/0024-headless-agent-runtime-and-turn-outcomes.md)。

## 目标

在 Tauri 宿主落地受控只读 `attachment://` 协议与 CSP 放行，并用原生 `getCurrentWebview().onDragDropEvent` + `read_image_files` 替换 `watch_image_drops` 私有通道，不引入任何未消费导出或额外重构。

## 范围

- 做：
  - `src-tauri/src/lib.rs`：在 `configure_builder` 注册 `register_uri_scheme_protocol("attachment", ...)`，从托管状态读取 `<db_parent>/attachments/`（覆盖生产 `app_data_dir` 与 `e2e-harness` 隔离目录）；仅接受 `GET` 与 `/{64位小写hex}.{png|jpg|webp|gif}`，返回 `Content-Type`、`Cache-Control: public, max-age=31536000, immutable` 与 `X-Content-Type-Options: nosniff`，非法或缺失返回 `404` 且零路径泄露。移除 `ImageDropSubscription`、`WindowEvent::DragDrop` 与 `watch_image_drops` 注册。
  - `src-tauri/tauri.conf.json`：更新 CSP `img-src 'self' attachment: http://attachment.localhost asset: data:`（兼容 macOS/Linux 与 Windows WebView2）。
  - `crates/runtime-dto`、`src-tauri/src/{commands.rs, image_intake.rs}`、`src-tauri/build.rs`、`src-tauri/capabilities/default.json`：删除 `ImageDropEventDto` 与 `watch_image_drops`，新增 `ReadImageFilesInput` 与 `read_image_files` 命令（调用 `ChatRuntime::intake_image_files`）；`capabilities/default.json` 删 `allow-watch-image-drops`，新增 `allow-read-image-files` 及仅绑定 `main` 窗口的 `"core:event:allow-listen"` 与 `"core:event:allow-unlisten"`。
  - `src-tauri/tests/{config_contract.rs, ipc_contract/acl.rs}`：保持 39 项命令契约同步；同步扩展 `config_contract.rs::EXPECTED_PLUGIN_PERMISSIONS` 与 `acl.rs::permission_to_acl_fixture` 纳入 `core:event:allow-listen`/`allow-unlisten`，断言 `allow-emit`、`allow-emit-to`、`default` 与 `*` 恒禁止；`acl.rs` 验证 `main` 本地源允许 `plugin:event|listen`/`unlisten` 与 `read_image_files`，拒绝 `plugin:event|emit`、`secondary` 与远端 origin；补充 `attachment://` 协议边界测试。
  - `eslint.config.js`、`src/types/ipc-chat.generated.ts`、`src/services/chat.ts`、`src/test/`、`src/app/tests/desktop-harness.test.helper.ts`、`e2e/tauri-mock.ts`、`src/features/chat/image-attachments.test.tsx`：保持 `@tauri-apps/api/event` 全仓禁止，仅在 `src/services/**` 放行 `onDragDropEvent` 并在 `src/test/layering.test.ts` 补正反样例；`services/chat.ts` 本地定义轻量拖放回调联合类型，使用 `getCurrentWebview().onDragDropEvent` + `invoke("read_image_files")` 实现 `watchImageDrops`（`await` 注册完成后复核 `signal.aborted` 立即调用 `unlisten()` 防竞态泄漏；暂不导出未被消费的 `attachmentUrl`，留待首个消费波 `T-139` 导出）；在 `src/test/tauri-mock/`（含 `types.ts` 移除旧 `ImageDropEventDto` 引用、于 `router.ts` 提供共享 `createEventPluginInternals()`）、`src/app/tests/desktop-harness.test.helper.ts`（在 `setupDesktopTestEnv` 注入并在 `resetDesktopTestEnv` 清理 `window.__TAURI_EVENT_PLUGIN_INTERNALS__`）与 `e2e/tauri-mock.ts` 统一注入 `window.__TAURI_EVENT_PLUGIN_INTERNALS__.unregisterListener`、`plugin:event|listen`/`unlisten`、`convertFileSrc` 与 `read_image_files`；更新 `image-attachments.test.tsx`（切为 `onDragDropEvent` + `read_image_files`，其私有替身同步补齐 `unregisterListener` 与 `convertFileSrc`）与 `frontend-hygiene.test.ts`（零 React JSX 组件改动）。
- 不做：
  - 不在此波削减 `crates/agent-runtime/src/runtime/image_intake.rs`（随 `LocalFile` 退场于 `T-139` 同步瘦身）；不导出无消费方的 `attachmentUrl`；不改 `get_attachment_data` 或 React UI 组件。

## 行为规格

1. **`attachment://` 受控只读边界**：
   - 给定合法 `GET` 请求 `attachment://localhost/{64hex}.png` 或 `http://attachment.localhost/{64hex}.png` 且磁盘存在原件，返回 `200`、对应 `Content-Type` 与 `immutable` 缓存头；给定大写 hex、`.svg`/非白名单扩展名、含 `..`/`/`/`%`/查询串、非 `GET` 或文件缺失，一律返回 `404`。
2. **最小事件权限与原生拖放**：
   - 给定桌面端文件拖放事件，仅经 `src/services/chat.ts` 监听 `onDragDropEvent` 并调用受控 `read_image_files` 执行 `protected_paths`、20 MiB 与魔数校验；任何 `plugin:event|emit` 或非 `main`/远端 origin 调用均被 ACL 拒绝。

## 验收项

| id | 描述 | 检查命令 |
|---|---|---|
| A1 | `runtime-dto --features ts-export`、`bun run ipc:check` 与 `src-tauri`（协议边界、39 命令 `config_contract` 与 ACL 契约）通过 | `cargo test -p runtime-dto --features ts-export`; `bun run ipc:check`; `cargo test -p zach-agent` |
| A2 | ESLint（`onDragDropEvent` 限 `src/services/`）、`layering.test.ts`、`frontend-hygiene.test.ts`、前端单测/类型与全仓门禁通过 | `bun run lint`; `bun run typecheck`; `bun run test`; `python harness/bin/hx.py gate` |

## 设计要点

- 协议物理根目录统一绑定至打开 SQLite 时的数据库父目录 `attachments/`，自动兼容生产 `app_data_dir` 与 `ZACH_AGENT_E2E_DATA_DIR` 真窗隔离目录；`attachmentUrl` 延迟至首个消费波 `T-139` 导出，保证零死导出。

## 待澄清

无。
