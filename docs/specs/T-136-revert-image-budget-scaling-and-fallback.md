---
status: todo
updated: 2026-12-13
task: T-136
---

# T-136：精简回退服务端图片缩放/GIF 归一、流前降级循环与按尺寸估算

依据 [ADR-0031](../architecture/adr/0031-minimal-dedup-image-pipeline.md)；前置依赖 [T-135](T-135-revert-image-snapshot-cache-and-tiers.md)。

## 目标

回退 `#254`（原 T-133）引入的服务端光栅重编、协议图片预算、流前 400/413/422 降级循环及按尺寸/协议公式估算，卸载 `agent-runtime` 的 `image` crate 依赖，恢复轻量化单文件 `image_hydration.rs` 与固定 `IMAGE_TOKEN_ESTIMATE = 1600`。

## 范围

- 做（按 `51872a3` 精确逆向清理）：
  - `crates/agent-runtime` & `Cargo.lock`：从 `crates/agent-runtime/Cargo.toml` 卸载 `image` 依赖并刷新 `Cargo.lock`；删除 `src/runtime/image_prepare.rs`、`src/runtime/image_hydration/{mod.rs, render.rs}` 与 `src/runtime/tests/image_budget_and_scaling.rs`，恢复轻量单文件 `src/runtime/image_hydration.rs`（覆盖用户与工具水化及 `supports_vision == Some(false)` 降级）；更新 `src/runtime/{mod.rs, tests.rs, turn_runner.rs, turn_runner/prep.rs}` 与 `tests/image_intake_and_hydration.rs`；将 `tests/chat_bridge/image_attachments.rs` 中 `custom_unknown_vision_model_auto_falls_back_on_upstream_400_image_rejection` 精简为校验 `supports_vision == None` 模型可正常携带图片请求不被前端/发送前拦截。
  - `crates/provider-common`：删除 `src/error.rs` 与 `src/lib.rs` 中 `is_image_input_rejected_error` 与上游 400/413/422 图片错误归一化逻辑；删除 `tests/image_error.rs` 及 `tests/integration.rs` 中 `mod image_error;`。
  - `crates/agent-core`：
    - `src/{error.rs, lib.rs}` 删除 `IMAGE_INPUT_REJECTED_CODE`、`CoreError::is_image_input_rejected()`、`CoreError::is_payload_too_large()`；
    - `src/runtime/{init.rs, mod.rs, state.rs, step.rs, trace.rs, tool_image_ext.rs}` 删除 `StreamOutcome::PreOutputImageRejected`、`TurnState.image_fallback_reason`、`StepTrace.image_fallback_attempted` 及 `tool_image_ext` 中的降级/判定辅助；
    - `src/ir/image.rs` 与 `src/lib.rs` 删除 `DEFAULT_OUTBOUND_IMAGE_MAX_DIM`、`MANY_IMAGES_THRESHOLD`、`MANY_IMAGES_MAX_DIM`、`MAX_IMAGE_RAW_DIMENSION`、`MAX_IMAGE_DECODE_PIXELS`、`scale_dimensions_to_max_edge` 与 `check_image_pixel_bounds`，`nonzero_dimensions` 恢复仅校验 `width == 0 || height == 0`；
    - 删除红区测试 `crates/agent-core/tests/image_fallback_loop.rs` 及 `tests/integration.rs` 中的 `mod image_fallback_loop;`，并严格按规则在 `harness/test-waivers.json` 登记被删的 4 个测试函数（`pre_output_image_rejected_downgrades_once_and_persists_across_turn_steps`、`http_413_triggers_fallback_only_when_request_contains_images`、`post_output_image_error_and_repeated_same_step_error_do_not_loop`、`context_window_overflow_keeps_priority_over_image_fallback_on_413`，**须由人类合并**）；
    - 更新 `tests/{manifest.rs, layering.rs, common/mod.rs, ir_capability.rs}`：保留 `FORBIDDEN_HEAVY_IMAGE_CRATES` 对 `agent-core` 的闭包禁用守卫，恢复 `IMAGE_LIMIT_CONSTS = ["MAX_IMAGE_FILE_BYTES", "MAX_TOTAL_ATTACHMENT_BYTES"]`，并从 `ir_capability.rs` 移除 `image_scaling_math_and_pixel_bomb_bounds_enforce_adr_0030`。
  - `crates/context-manager`：删除 `estimate.rs` 中 `ImageTokenContext`、`estimate_image_tokens` 与模型/协议公式，恢复全部图片按固定常量 `IMAGE_TOKEN_ESTIMATE = 1600` 估算；清理 `lib.rs`、`pipeline/{split.rs, summarize.rs, waterline.rs}` 与 `prune/{mod.rs, truncate.rs}` 的 `img_ctx` 透传，并同步更新 `tests/{estimate.rs, pipeline.rs}`。
  - `crates/tool-fs/src/tests.rs`：删除 `read_image_rejects_decompression_bombs_but_allows_large_valid_images`（`read.rs` 已受 `MAX_IMAGE_FILE_BYTES` 与非零宽高校验约束且后端不再解码像素）。
- 不做：
  - 不改 Schema v12、`ToolImageRef` 枚举、跨轮 `#N`、IPC 命令或前端 UI（分别归 T-137～T-142）。

## 行为规格

1. **零后端像素编解码库与轻量水化**：
   - 给定 `agent-runtime` 依赖树与 `Cargo.lock`，不再引入 `image` 及其传递编解码依赖；`ImageHydrationHook` 直接水化合规原图或按 `supports_vision == Some(false)` 降级，不执行服务端缩放、GIF 拆帧或预算淘汰；`supports_vision == None` 模型继续允许发送图片。
2. **固定图片 Token 估算与无流前拒图重试**：
   - 给定任意协议与尺寸的 `Image`/`ImageRef`/`ToolImageRef`，`context-manager` 一律按 `IMAGE_TOKEN_ESTIMATE = 1600` 估算；`AgentRuntime` 不再因上游 400/413/422 图片错误触发降级重发循环。

## 验收项

| id | 描述 | 检查命令 |
|---|---|---|
| A1 | `agent-core` 依赖守卫/内核集成测试、`provider-common` 与 `context-manager` 固定 1600 估算全绿 | `cargo test -p agent-core -p provider-common -p context-manager` |
| A2 | `agent-runtime`（含单文件 `image_hydration.rs`）与 `tool-fs` 全绿，且 `crates/agent-runtime/Cargo.toml` 与依赖树不含 `image` | `cargo test -p agent-runtime -p tool-fs`; `cargo tree -p agent-runtime`（确认无 `image` crate） |
| A3 | `harness/test-waivers.json` 覆盖全部被删测试函数且全仓门禁通过（本 PR 由人类合并） | `python harness/bin/hx.py gate` |

## 设计要点

- 删除红区文件 `crates/agent-core/tests/image_fallback_loop.rs` 须在 `harness/test-waivers.json` 列齐上述 4 个测试函数名并说明因回退流前图片降级循环特性而整体移除，按 `AGENTS.md` 第 5 条交由人类合并。

## 待澄清

无。
