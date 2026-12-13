---
status: done
updated: 2026-12-13
task: T-133
---

# T-133：图片协议预算、服务端缩放/GIF 归一、视觉兜底与按尺寸估算

演进 [ADR-0030](../architecture/adr/0030-multimodal-image-attachments-and-retention.md) 与 [ADR-0025](../architecture/adr/0025-context-management-and-compaction.md)；对应图片处理链路审查清单 PR-B（问题 #2、#3、#8）。

## 目标

让后端图片预算、工具图与 GIF 服务端缩放/首帧归一、整请求图片总量控制、上游图片类 400/413/422 流前自动降级、`supports_vision == None` 兜底与按尺寸/协议的图片 Token 估算全部对齐各家 Provider 真实限制，消除坏图/超限图/动图与超额历史图引发的会话持续毒化。

## 官方限值核实摘要

- **Anthropic Messages API**（`platform.claude.com/docs/en/build-with-claude/vision`、`platform.claude.com/docs/en/api`）：直连单图 Base64 `10 MB`（旧版 `5 MB`）、请求体 `128 MB`（旧版 `32 MB`）、单边 `8000x8000 px`、`<= 100` 图（200k 窗口）或 `<= 600` 图（大窗口）；请求内 `> 20` 图须 `<= 3000 px`（历史为 `2000 px`）；动图 GIF 仅取第 1 帧；Token 按 `ceil(w/28) * ceil(h/28)` 计（旧速算 `w*h/750`），标准档封顶 `1568 px` / `1568` tokens，Claude 4.7+ 高分档封顶 `2576 px` / `4784` tokens。
- **Amazon Bedrock / Google Vertex AI**（`docs.aws.amazon.com`、`docs.cloud.google.com/vertex-ai/generative-ai/docs/partner-models/claude`）：Bedrock 单图 `3.75 MiB` 原始 / `5 MB` Base64、`<= 20` 图 / 请求、`20 MB` 总请求；Vertex 伙伴文档仍标单图 `5 MB`、最多 `100` 图、管理环境总请求约 `30–32 MB`。
- **OpenAI Responses & Chat**（`developers.openai.com/api/docs/guides/images-vision`）：仅支持 PNG/JPEG/WEBP 与 **非动画 GIF**（动图报错）；单图 `20 MB`、图片总载荷 `50 MB`（总请求 `512 MB`）、`500–1500` 图；瓦片模型（`gpt-4o`/`4.1` 等）缩入 `2048x2048` 后短边缩至 `768px` 按 `85 + 170 * tiles(512)` 计；Patch 模型（`gpt-5` / `gpt-4.1-mini/nano`）按 `32x32` patch（上限 `1536`）× 系数（`1.2` / `1.62` / `2.46`）计。
- **其他内置预设**：智谱 GLM 约 `5 MB` / `6000 px`；通义 DashScope 约 `10 MB` / `16M px`；Moonshot 请求体 `100 MB`；OpenRouter 透传底层限制。

## 范围

- **做**：
  - `crates/agent-core`（严守零重依赖，禁止引入图片编解码库）：新增共享图片像素/安全上限常量、`scale_dimensions_to_max_edge` 纯整数缩放算子、`IMAGE_INPUT_REJECTED_CODE` 与 `CoreError::is_image_input_rejected()` / `is_payload_too_large()`、以及 `AgentRuntime` 步内流前图片拒收一次性降级恢复路径（`StreamOutcome::PreOutputImageRejected` + 本轮记忆降级原因）。
  - `crates/provider-common`：在 `error.rs` 识别各家上游 HTTP `400 | 413 | 422` 图片拒收错误并归一化为 `IMAGE_INPUT_REJECTED_CODE`（严防与上下文超窗、鉴权、限流、输出上限参数错误混淆）。
  - `crates/agent-runtime`：引入最小纯 Rust 特性集 `image`（`default-features = false, features = ["png", "jpeg", "webp", "gif"]`），新增 `image_prepare.rs` 并升级 `image_hydration.rs`、`prep.rs`、`turn_runner.rs`，实现按连接分层的单图/整请求预算、工具图与大图缩放、动图 GIF 首帧静态化、超预算二次压小与最旧历史图占位淘汰。
  - `crates/tool-fs`：`read.rs` 增加单边 `32_768 px` 与总像素 `100 MP` 防解压缩炸弹上限，合法大图交水化层缩放。
  - `crates/context-manager`：`estimate.rs` 按水化后等效尺寸、`ProtocolKind` 与已知模型族系计算图片 Token，无尺寸回退 `IMAGE_TOKEN_ESTIMATE = 1600`，贯通 `waterline` / `split` / `summarize` / `prune`。
  - `docs/architecture/adr/0030-multimodal-image-attachments-and-retention.md`：同步修订并更新机械守卫清单。
- **不做**：
  - 不处理 PR-C（#5 `LocalFile` 同轮快照一致性、#6 持久化水化缓存与 IPC 零大图传输）。
  - 不修改前端纯 UI 组件（设置页 `ModelOverrideControl` 的 `supportsVision` 三态开关与 `model-overrides-draft.ts` 字段保活留待独立 UI 小 PR；前端 `MAX_IMAGE_DIMENSION` 暂保持 `2048`，多图 `> 20` 由后端出站统一压至 `2000px`）。

## 行为规格

1. **按连接分层的单图与整请求预算（`ProviderImageBudget`）**：
   - 官方 `Anthropic` 预设：单图 Base64 `<= 10 MB`，整请求 `<= 100` 图、图片 Base64 总量 `<= 64 MB`。
   - `Custom` Anthropic 网关（兼容 Bedrock/Vertex/中转）与 `Zhipu`：单图 Base64 `<= 5 MB`（约 `<= 3.75 MiB` 原始），整请求 `<= 20` 图、总量 `<= 20 MB`。
   - `Dashscope`：单图 Base64 `<= 10 MB`，整请求 `<= 50` 图、总量 `<= 32 MB`。
   - 其他 OpenAI 家族（`OpenAI` / `DeepSeek` / `OpenRouter` / `Moonshot` / `Custom OpenAI`）：单图 Base64 `<= 20 MB`，整请求 `<= 50` 图、总量 `<= 32 MB`。
   - 默认最大长边 `<= 2048 px`；当单请求候选图片总张数 `> 20` 时自动收紧至 `<= 2000 px`。
2. **服务端光栅缩放与动图 GIF 首帧静态化**：
   - 给定超过目标长边或单图 Base64 上限的工具图（`LocalFile` / `Attachment`）或用户附件；当 `ImageHydrationHook` 出站水化时；那么在内存中按 EXIF 方向校正并等比缩放到目标长边，无透明通道走 JPEG 质量阶梯（`88/78/65` + 必要时降分辨率），含透明通道走 PNG（必要时降分辨率），直至满足单图 Base64 上限；若仍无法满足或解码失败则确定性降级为占位文本，绝不修改工作区原件或 SQLite 原始附件。
   - 给定多帧动图 GIF；当 `ImageHydrationHook` 水化送模时；那么提取第 1 帧并按目标上限重编码为静态 PNG/JPEG，并附 `[animated GIF: first frame extracted]` 文本说明，确保 OpenAI 与其他网关均不因动图报错；单帧静态 GIF 未超限时原字节直通，超限时同上缩放转静态 PNG/JPEG。
   - 给定尺寸超过 `32_768 px` 单边或 `100 MP` 总像素的异常图；当 `tool-fs::read` 读取或 `image_prepare` 处理时；那么直接拒绝/降级以防解压缩炸弹 OOM。
3. **整请求总量预算与历史用户图降级**：
   - 给定单次请求中历史用户图与当前步工具图总张数或总 Base64 字节超限；当 `ImageHydrationHook` 水化时；那么优先保留当前步工具图与最新用户轮图片：
     - 若总张数未超限仅总字节超限，先对较早历史用户图执行二次降采样（长边 `<= 1024 px`、较紧字节上限）；
     - 若张数或字节仍超限，按最旧优先将超额历史用户图在水化输出中折叠为 `[Image #N | filename: <name> | omitted: request image budget exceeded (use #N to re-attach if needed)]`（历史记录与 UI 气泡不受影响）。
4. **上游图片类 `400`/`413`/`422` 流前恢复与 `supports_vision == None` 策略**：
   - 目录外自定义模型（`supports_vision == None`）继续放行发送图片，不因设置页暂缺开关阻断视觉模型。
   - 给定模型尚未产出任何内容块（`!emitted_block_output`）且本步请求包含图片；当上游返回被识别为 `IMAGE_INPUT_REJECTED_CODE` 的 `400`/`413`/`422` 错误，或非上下文超窗的 HTTP `413` 错误时；那么 `AgentRuntime` 在本步内最多触发 1 次图片降级重试，将请求中所有图片与引用替换为 `[Image #N | filename: <name> | omitted: upstream rejected image (<reason>); inform the user you cannot view this image]`（工具图对应 `[image <label> | omitted: upstream rejected image (<reason>)]`），并在本轮后续步骤沿用该降级状态，彻底消除会话持续毒化。
   - 上下文超窗错误（`is_context_window_exceeded`）仍保持最高优先，走原 `PreOutputOverflow` 压缩恢复分支，互不干扰。
5. **按水化后尺寸与协议/模型族系估算图片 Token**：
   - 给定携带非零 `(width, height)` 的 `ContentBlock::ImageRef` 或 `ToolImageRef`；当 `context-manager` 计算估算值时；那么先按 `DEFAULT_OUTBOUND_IMAGE_MAX_DIM`（`2048`）计算等效送模尺寸，再按 `ProtocolKind` + `model` 估算：
     - `AnthropicMessages`：Claude 4.7+/5.x 档按长边 `2576` / 上限 `4784` tokens，其余按标准档长边 `1568` / 上限 `1568` tokens，按 `ceil(w/28) * ceil(h/28)` 计；
     - `OpenAiResponses` / `OpenAiChatCompletions`：`gpt-5*`（× `1.20`）、`gpt-4.1-mini*`（× `1.62`）、`gpt-4.1-nano*`（× `2.46`）按 `32x32` patch（上限 `1536`）计；其余按瓦片公式（缩入 `2048x2048` -> 短边 `<= 768` -> `85 + 170 * tiles(512)`）计；
   - 无尺寸的裸 `Image` 或 `0x0` 尺寸回退 `IMAGE_TOKEN_ESTIMATE`（`1600`）。

## 验收项

| id | 描述 | 检查命令 |
|---|---|---|
| A1 | `agent-core` 零重依赖守卫、常量唯一来源与流前图片拒收一次性恢复单测/集成测试全绿 | `cargo test -p agent-core --test integration` |
| A2 | `provider-common` 图片错误分类（含反误判边界）与 `context-manager` 按尺寸/协议/模型估算全绿 | `cargo test -p provider-common -p context-manager` |
| A3 | `agent-runtime` 分层预算、工具大图缩放、动图 GIF 首帧静态化、超预算二次压小/最旧淘汰与 `tool-fs` 解压缩炸弹守卫全绿 | `cargo test -p agent-runtime -p tool-fs` |
| A4 | ADR-0030 同步修订且全仓门禁全绿 | `python harness/bin/hx.py gate` |

## 设计要点

- **保持 `agent-core` 零重依赖**：`image` crate 仅引入 `crates/agent-runtime/Cargo.toml`（禁用默认特性，仅启用纯 Rust `png`/`jpeg`/`webp`/`gif`），`agent-core` 仅放纯常量、整数缩放函数、错误分类判定与恢复循环。
- **不改 `AgentEvent` / `Storage` / SQLite Schema**：不产生跨端 IPC 破坏性变更，保持 PR-B 聚焦纯后端且控制生产改动体量。
- **单一事实缩放公式**：`scale_dimensions_to_max_edge` 定义在 `agent-core/src/ir/image.rs`，由 `context-manager` 估算与 `agent-runtime` 缩放共同复用。

## 待澄清

无（6 项策略取舍已按推荐方案确认）。
