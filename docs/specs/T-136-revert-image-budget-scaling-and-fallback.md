---
status: done
updated: 2026-12-13
task: T-136
---

# T-136：清除流前拒图重试与静默淘汰，收敛按需发送处理并统一估算尺寸

依据 [ADR-0031](../architecture/adr/0031-minimal-dedup-image-pipeline.md)；前置依赖 [T-135](T-135-revert-image-snapshot-cache-and-tiers.md)。

## 目标

移除流前 400/413/422 拒图自动重试循环与历史图静默淘汰逻辑，保留最小 `image` crate 收敛三步按需发送处理，并将发送目标尺寸计算纯函数收口到 `agent-core` 由估算与编解码共用。

## 范围

- 做：
  - `crates/agent-core`：
    - `src/{error.rs, lib.rs}` 与 `src/runtime/{init.rs, mod.rs, state.rs, step.rs, trace.rs, tool_image_ext.rs}`：删除 `IMAGE_INPUT_REJECTED_CODE`、`CoreError::is_image_input_rejected()`、`CoreError::is_payload_too_large()`、`StreamOutcome::PreOutputImageRejected`、`TurnState.image_fallback_reason`、`StepTrace.image_fallback_attempted` 及 `tool_image_ext` 中降级重试辅助；
    - `src/ir/image.rs` & `src/lib.rs`：保留 `DEFAULT_OUTBOUND_IMAGE_MAX_DIM`（`2000`）、`MAX_IMAGE_RAW_DIMENSION`（`32_768`）、`MAX_IMAGE_DECODE_PIXELS`（`100_000_000`）、`scale_dimensions_to_max_edge` 与 `check_image_pixel_bounds`；新增零依赖纯函数 `outbound_image_max_edge(protocol, model)` 与 `compute_outbound_image_dimensions(width, height, protocol, model)`（已知 Claude 4.7+ 取 `2576`、标准 Claude 取 `1568`、已知 OpenAI 视觉模型取 `2048`，未知模型一律保守取 `DEFAULT_OUTBOUND_IMAGE_MAX_DIM = 2000`），持续满足 `manifest.rs` 与 `layering.rs` 禁用像素解码库守卫；
    - 删除红区测试 `crates/agent-core/tests/image_fallback_loop.rs` 及 `tests/integration.rs` 中的 `mod image_fallback_loop;`，严格按规则在 `harness/test-waivers.json` 登记被删 4 个测试函数（`pre_output_image_rejected_downgrades_once_and_persists_across_turn_steps`、`http_413_triggers_fallback_only_when_request_contains_images`、`post_output_image_error_and_repeated_same_step_error_do_not_loop`、`context_window_overflow_keeps_priority_over_image_fallback_on_413`，**须由人类合并**）。
  - `crates/provider-common`：删除 `src/{error.rs, lib.rs}` 中 `is_image_input_rejected_error` 与上游图片错误归一化；删除 `tests/image_error.rs` 及 `tests/integration.rs` 中 `mod image_error;`。
  - `crates/context-manager`：`estimate.rs` 删除独立二次缩放偏差，改用 `agent_core::compute_outbound_image_dimensions` 计算最终发送宽高；仅对有效尺寸且匹配已知模型规则估算 Token，缺尺寸或未知模型/规则统一回退 `IMAGE_TOKEN_ESTIMATE = 1600`（不另设固定图片 Token 配额）；同步 `tests/{estimate.rs, pipeline.rs}`。
  - `crates/agent-runtime` & `src/features/chat/state/use-chat-stream-runner.test.tsx`：保留 `crates/agent-runtime/Cargo.toml` 最小纯 Rust `image` crate（`png`, `jpeg`, `webp`, `gif`）与 `image_prepare.rs`；用户图与工具图共用三步按需处理（① `needs_raster_preparation` 满足即零解码复用原字节；② `ProviderImageBudget` 复用 `agent_core::outbound_image_max_edge` 在内存一次性缩放完整画面，保留 EXIF 校正、透明通道、动图 GIF 首帧静态化与 `512 MiB`/像素上限，不落盘、不缓存；③ 删除 `image_hydration` 中静默淘汰历史图与二次降采样逻辑；**刚性前置约束与一次性移交**：在 `turn_runner.rs` 调用 `resolve_run_workspace_and_session`（`create_session`）与 `persist_turn_attachments_if_needed` 之前，同步加载最新压缩 `first_kept_seq` 之后的活跃 `Role::User` 历史图，与本轮待发图共同按统一的 `prepare_outbound_image` 缩放后出站字节核算整请求张数与总编码字节，超限即同步返回 `IpcError`，绝不建空会话、绝不写消息、绝不发 `StartRunAck`；预检通过后将本次产出的合规发送副本装入一次性内存槽位 `Mutex<Option<...>>` 移交 `ImageHydrationHook`，首次 `before_model` 以 `.take()` 取出并立即清空槽位供第 0 步复用、请求构筑完毕即释放，避免首次请求重复编解码且严禁跨步/跨轮缓存；`ImageHydrationHook::before_model` 共用同一预算规则负责运行中后续工具步 `step >= 1` 新增工具图超限拒收与内部兜底）；同步更新 `tests/{image_budget_and_scaling.rs, image_intake_and_hydration.rs}` 与 `tests/chat_bridge/image_attachments.rs`（`supports_vision == None` 正常放行不拦截；新增契约单测验证：已有近上限历史用户图继续发送超张数/超总出站字节时同步返回 `Err` 且历史消息数不增，新会话发超限组合时同步返回 `Err` 且全库零空会话行残留，以及第 0 步预检合规副本仅在首次请求复用一次且 `step >= 1` 槽位已空不形成跨步缓存），并在 `use-chat-stream-runner.test.tsx` 验证 `send_message` 拒收时前端完整保留用户草稿正文与待发图片顺序；保留 `tool-fs/src/read.rs` 像素炸弹防线。
- 不做：
  - 不改 SQLite Schema、跨轮 `#N`、`ToolImageRef` 或 `20 MiB` 用户原件直入库契约（由 `T-137`～`T-143` 处理）。

## 行为规格

1. **三步按需处理、第 0 步零落盘拒收与一次性移交**：
   - 给定原图已满足当前模型长边、字节、格式（含静态 GIF）与 EXIF 方向要求，跳过像素解码直接复用原字节；超限时仅在内存生成完整合规副本（未知模型沿用 `2000px`）；第 0 步发送若活跃历史用户图叠加本轮待发图按缩放后出站字节仍超张数或总编码字节，必须在建会话、写消息与发 `StartRunAck` 前同步返回错误（零空会话、零脏消息、前端保留草稿正文与图片顺序）；第 0 步预检通过的发送副本通过一次性 `.take()` 移交首次模型请求复用并在请求构筑结束后释放（不重复压缩、不跨步缓存）；运行中工具步（`step >= 1`）超限由 `before_model` 显式报错且不静默淘汰历史图。
2. **统一发送尺寸与已知规则估算**：
   - 给定已知模型（如 `claude-opus-4-7` `2576px`、`gpt-4o` `2048px`），`context-manager::estimate` 与 `agent-runtime::image_prepare` 从 `agent_core::compute_outbound_image_dimensions` 获得完全一致的最终发送宽高；缺尺寸或未知模型回退 `1600`。

## 验收项

| id | 描述 | 检查命令 |
|---|---|---|
| A1 | `agent-core` 尺寸纯函数/依赖守卫、`provider-common` 与 `context-manager`（无二次缩放偏差、未知规则回退 1600）通过 | `cargo test -p agent-core -p provider-common -p context-manager` |
| A2 | `agent-runtime`（fast-path、EXIF/透明/GIF、整请求超限报错无静默淘汰）、`tool-fs` 与前端草稿/图片顺序保留单测通过 | `cargo test -p agent-runtime -p tool-fs`; `bun run test` |
| A3 | `harness/test-waivers.json` 覆盖被删 4 个测试函数且全仓门禁通过（本 PR 由人类合并） | `python harness/bin/hx.py gate` |

## 设计要点

- 保留最小 `image` crate 并去除高复杂度重试与淘汰状态机，同时通过把 `outbound_image_max_edge` 下沉进 `agent-core` 彻底消除估算器与编解码器之间的尺寸偏差。

## 待澄清

无。
