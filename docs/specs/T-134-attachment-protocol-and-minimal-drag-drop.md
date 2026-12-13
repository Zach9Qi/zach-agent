---
status: todo
updated: 2026-12-13
task: T-134
---

# T-134：`attachment://` 受控协议与原生受控拖放替换

依据 [ADR-0031](../architecture/adr/0031-minimal-dedup-image-pipeline.md)、[ADR-0010](../architecture/adr/0010-tauri-ipc-streaming-and-window-shell.md) 与 [ADR-0024](../architecture/adr/0024-headless-agent-runtime-and-turn-outcomes.md)。

## 目标

在 Tauri 宿主落地受控只读 `attachment://` 协议与 CSP 放行，并用原生 `getCurrentWebview().onDragDropEvent` + `read_image_files` 替代 `watch_image_drops` 私有通道（暂不删 `image_intake.rs` 祖先链校验，待 T-135 同步移除 `LocalFile` 后统一瘦身）。

## 范围

- 做：
  - `src-tauri/src/lib.rs`：在 `configure_builder` 中通过 `register_uri_scheme_protocol("attachment", ...)` 注册受控协议，从托管状态解析 `<db_parent>/attachments/`（兼容生产 `app_data_dir` 与 `e2e-harness` 隔离目录）；仅放行 `GET` 且路径严格匹配 `/{64位小写hex}.{png|jpg|webp|gif}`，返回 `Content-Type`、`Cache-Control: public, max-age=31536000, immutable` 与 `X-Content-Type-Options: nosniff`，非法请求或文件缺失返回 `404`（不暴露本机路径）。移除 `ImageDropSubscription`、`WindowEvent::DragDrop` 与 `watch_image_drops` 处理器注册。
  - `src-tauri/tauri.conf.json`：更新 `csp` 的 `img-src` 为 `'self' attachment: http://attachment.localhost asset: data:`（兼容 macOS/Linux 与 Windows WebView2）。
  - `runtime-dto`、`src-tauri/src/{commands.rs, image_intake.rs}`、`src-tauri/build.rs`、`src-tauri/capabilities/default.json`：移除 `ImageDropEventDto` 与 `watch_image_drops`，新增 `ReadImageFilesInput` 与 `read_image_files` 命令（委托 `ChatRuntime::intake_image_files` 执行既有路径防线、20 MiB 与魔数校验）；`capabilities/default.json` 移除 `allow-watch-image-drops`、新增 `allow-read-image-files` 及仅绑定 `main` 窗口的 `"core:event:allow-listen"` 与 `"core:event:allow-unlisten"`。
  - `src-tauri/tests/{config_contract.rs, ipc_contract/acl.rs}`：保持 39 项命令契约对齐；同步扩展 `config_contract.rs::EXPECTED_PLUGIN_PERMISSIONS` 与 `acl.rs::permission_to_acl_fixture` 纳入 `core:event:allow-listen` / `allow-unlisten`，断言 `allow-emit`、`allow-emit-to`、`default` 与 `*` 恒禁止，验证 `main` 本地源放行 `plugin:event|listen`/`unlisten` 与 `read_image_files`，并拒绝 `plugin:event|emit`、`secondary` 窗口与远端 origin；补充 `attachment://` 协议请求单元测试。
  - `eslint.config.js`、`src/types/ipc-chat.generated.ts`、`src/services/chat.ts`、`src/test/`、`e2e/tauri-mock.ts`、`src/features/chat/image-attachments.test.tsx`：维持 `@tauri-apps/api/event` 全仓禁止，仅放开 `src/services/**` 调用 `onDragDropEvent` 并在 `src/test/layering.test.ts` 补正反样例；`services/chat.ts` 改为本地定义轻量拖放回调联合类型并用 `getCurrentWebview().onDragDropEvent` + `read_image_files` 实现 `watchImageDrops`（暂不提前导出 `attachmentUrl`，留到 T-135 与首个生产调用方同波落地以避免 `scanDeadExports` 报错）；在 `src/test/tauri-mock/`（含 `types.ts` 移除旧 `ImageDropEventDto` 引用）与 `e2e/tauri-mock.ts` 注入 `window.__TAURI_EVENT_PLUGIN_INTERNALS__.unregisterListener`、`plugin:event|listen`/`unlisten`、`convertFileSrc` 与 `read_image_files`；更新 `image-attachments.test.tsx`（切为 `onDragDropEvent` + `read_image_files`）与 `frontend-hygiene.test.ts`（零 React JSX 组件改动）。
- 不做：
  - 不删 `crates/agent-runtime/src/runtime/image_intake.rs` 的祖先链校验与 `read_verified_image_bytes`（留给 T-135 与 `ToolImageRef::LocalFile` 一并收口）；不改 Schema、`get_attachment_data` 或 React UI 组件。

## 行为规格

1. **`attachment://` 受控边界**：
   - 给定合法 `GET attachment://localhost/{64hex}.png` 或 `http://attachment.localhost/{64hex}.png` 且磁盘存在原件，那么返回 `200`、精确 `image/png` MIME 与 `immutable` 缓存头；给定大写 hex、`.svg`/非白名单扩展名、含 `..`/`/`/`%`/查询串、非 `GET` 或文件缺失，那么一律返回 `404` 且响应体不含系统路径。
2. **最小权限拖拽读图与清理无崩溃**：
   - 给定用户拖入图片路径列表，那么前端仅经 `src/services/chat.ts` 捕获 `onDragDropEvent` 并调用 `read_image_files` 读取校验，组件卸载调用 `unlisten()` 零异常；任何发往 `secondary`、远端 origin 或 `plugin:event|emit` 的调用均被 ACL 拒绝。

## 验收项

| id | 描述 | 检查命令 |
|---|---|---|
| A1 | `runtime-dto`、`agent-runtime` 既有 `image_intake` 单测与 `bun run ipc:check` 通过 | `cargo test -p runtime-dto --features ts-export`; `cargo test -p agent-runtime image_intake`; `bun run ipc:check` |
| A2 | `attachment://` 协议边界测试、`config_contract` 与 `ipc_contract` ACL 契约（含 `allow-listen` 放行与 `emit`/越权拒绝）通过 | `cargo test -p zach-agent` |
| A3 | `eslint`（`onDragDropEvent` 仅限 `src/services/`）、`layering.test.ts`、`image-attachments.test.tsx`、`frontend-hygiene.test.ts`、`tsc` 与全仓门禁通过 | `bun run lint`; `bun run typecheck`; `bun run test`; `python harness/bin/hx.py gate` |

## 设计要点

- 将 `AttachmentsDir` 收口到打开 SQLite 库时的父目录状态，使生产与 `e2e-harness` 共享同一 `attachment://` 物理根目录解析逻辑。

## 待澄清

无。
