---
status: todo
updated: 2026-12-13
task: T-134
---

# T-134：`attachment://` 受控协议、原生拖放替换与 `image_intake` 瘦身

依据 [ADR-0031](../architecture/adr/0031-minimal-dedup-image-pipeline.md)、[ADR-0010](../architecture/adr/0010-tauri-ipc-streaming-and-window-shell.md) 与 [ADR-0024](../architecture/adr/0024-headless-agent-runtime-and-turn-outcomes.md)。

## 目标

在 Tauri 宿主落地受控只读 `attachment://` 协议与 CSP 放行，用原生 `getCurrentWebview().onDragDropEvent` + `read_image_files` 替代 `watch_image_drops` 私有通道，并大幅精简 `image_intake.rs` 中过重的多级 TOCTOU 校验。

## 范围

- 做：
  - `src-tauri/src/lib.rs`：在 `configure_builder` 中通过 `register_uri_scheme_protocol("attachment", ...)` 注册受控协议，从托管状态解析 `<db_parent>/attachments/`（兼容生产 `app_data_dir` 与 `e2e-harness` 隔离目录）；仅放行 `GET` 且路径严格匹配 `/{64位小写hex}.{png|jpg|webp|gif}`，返回 `Content-Type`、`Cache-Control: public, max-age=31536000, immutable` 与 `X-Content-Type-Options: nosniff`，非法请求或文件缺失返回 `404`（不暴露本机路径）。移除 `ImageDropSubscription`、`WindowEvent::DragDrop` 与 `watch_image_drops` 处理器注册。
  - `src-tauri/tauri.conf.json`：更新 `csp` 的 `img-src` 为 `'self' attachment: http://attachment.localhost asset: data:`（兼容 macOS/Linux 与 Windows WebView2）。
  - `runtime-dto`、`src-tauri/src/{commands.rs, image_intake.rs}`、`src-tauri/build.rs`、`src-tauri/capabilities/default.json`：移除 `ImageDropEventDto` 与 `watch_image_drops`，新增 `ReadImageFilesInput` 与 `read_image_files` 命令（委托 `ChatRuntime::intake_image_files` 执行 `protected_paths`、`MAX_RAW_IMAGE_INTAKE_BYTES` 20 MiB 与魔数校验）；`capabilities/default.json` 移除 `allow-watch-image-drops`、新增 `allow-read-image-files` 及仅绑定 `main` 窗口的 `"core:event:allow-listen"` 与 `"core:event:allow-unlisten"`。
  - `crates/agent-runtime/src/runtime/image_intake.rs`：删除 200 余行逐级祖先目录重遍历与 macOS 根别名特判（`parse_absolute_image_components`、`verify_child_dir_no_drift` 等），保留规范空白/相对片段拦截、单一 `fs::canonicalize`、符号链接/重解析点校验、`protected_paths`、`MAX_RAW_IMAGE_INTAKE_BYTES` 与 `inspect_image_bytes`。
  - `src-tauri/tests/{config_contract.rs, ipc_contract/acl.rs}`：保持 39 项命令契约对齐；`config_contract.rs` 仅允许 `core:event:allow-listen`/`allow-unlisten`，断言 `allow-emit`、`allow-emit-to`、`default` 与 `*` 恒禁止；`acl.rs` 验证 `main` 本地源放行 `plugin:event|listen`/`unlisten` 与 `read_image_files`，并拒绝 `plugin:event|emit`、`secondary` 窗口与远端 origin；补充 `attachment://` 协议请求单元测试。
  - `eslint.config.js`、`src/types/ipc-chat.generated.ts`、`src/services/chat.ts`、`src/test/`：维持 `@tauri-apps/api/event` 全仓禁止，仅允许 `src/services/` 内调用 `onDragDropEvent`；`services/chat.ts` 用 `getCurrentWebview().onDragDropEvent` + `read_image_files` 实现 `watchImageDrops`，并导出基于 `convertFileSrc` 的 `attachmentUrl(sha256, mediaType)`；更新 `tauri-mock` 支持 `convertFileSrc` 与 `read_image_files`、`frontend-hygiene.test.ts` 对齐命令列表（零 React UI 组件改动）。
- 不做：
  - 不改 Schema、`ToolImageRef`、`get_attachment_data` 或 React UI 组件（由 T-135～T-138 处理）。

## 行为规格

1. **`attachment://` 受控边界**：
   - 给定合法 `GET attachment://localhost/{64hex}.png` 或 `http://attachment.localhost/{64hex}.png` 且磁盘存在原件，那么返回 `200`、精确 `image/png` MIME 与 `immutable` 缓存头；给定大写 hex、`.svg`/非白名单扩展名、含 `..`/`/`/`%`/查询串、非 `GET` 或文件缺失，那么一律返回 `404` 且响应体不含系统路径。
2. **最小权限拖拽读图与 `image_intake` 精简**：
   - 给定用户拖入图片路径列表，那么前端仅经 `src/services/chat.ts` 捕获 `onDragDropEvent` 并调用 `read_image_files`；后端经单次 `canonicalize` + 链接拦截 + `protected_paths` + 20 MiB 与魔数校验后返回受支持光栅图；任何发往 `secondary`、远端 origin 或 `plugin:event|emit` 的调用均被 ACL 拒绝。

## 验收项

| id | 描述 | 检查命令 |
|---|---|---|
| A1 | `image_intake` 精简路径安全单测（符号链接/重解析点、`protected_paths`、20 MiB 上限、魔数）、`runtime-dto` 与 `bun run ipc:check` 通过 | `cargo test -p runtime-dto --features ts-export`; `cargo test -p agent-runtime image_intake`; `bun run ipc:check` |
| A2 | `attachment://` 协议边界测试、`config_contract` 与 `ipc_contract` ACL 契约（含 `allow-listen` 放行与 `emit`/越权拒绝）通过 | `cargo test -p zach-agent` |
| A3 | `eslint`（`onDragDropEvent` 仅限 `src/services/`）、`layering.test.ts`、`frontend-hygiene.test.ts`、`tsc` 与全仓门禁通过 | `bun run lint`; `bun run typecheck`; `bun run test`; `python harness/bin/hx.py gate` |

## 设计要点

- 将 `AttachmentsDir` 收口到打开 SQLite 库时的父目录状态，使生产与 `e2e-harness` 共享同一 `attachment://` 物理根目录解析逻辑。

## 待澄清

无。
