---
status: blocked
updated: 2026-12-13
task: T-133
---

# T-133：图片协议预算、服务端缩放/GIF 归一、视觉兜底与按尺寸估算

演进 [ADR-0030](../architecture/adr/0030-multimodal-image-attachments-and-retention.md) 与 [ADR-0025](../architecture/adr/0025-context-management-and-compaction.md)；对应审查清单 PR-B（问题 #2、#3、#8）。

## 目标

让后端图片预算、工具图/GIF 缩放归一、上游图片类 400/413 恢复、`supports_vision == None` 策略与按尺寸/协议的图片 Token 估算全部对齐各家 Provider 真实限制，消除单图超限、动画 GIF 与超额图片引发的会话持续毒化。

## 前置核实与官方限值基线

1. **代码核实（基于 `origin/main` @ `c1f5f07`）**：
   - **#2(a) Base64 字节差异**：`MAX_IMAGE_FILE_BYTES = 5 MiB`（`crates/agent-core/src/ir/image.rs`）按原始二进制校验，Base64 编码后约 `6.99 MB`（`6.67 MiB`），高于 Bedrock（`5 MB` Base64）与 Vertex 伙伴文档（`5 MB`）及智谱（`5 MB`）限制。
   - **#2(b) GIF 未缩放与动图风险**：前端 `src/features/chat/attachments/image-attachments.ts` 对 `image/gif` 跳过缩放（单测放行 `3000x3000`）；后端 `parse_gif` 仅读宽高、不检像素上限与多帧动画；OpenAI 拒绝动画 GIF。
   - **#2(c) 工具图无像素上限与缩放**：`crates/tool-fs/src/read.rs`、`crates/agent-core/src/runtime/tool_image_ext.rs` 与 `crates/agent-runtime/src/runtime/image_hydration.rs` 均仅检 `width > 0 && height > 0` 与 `5 MiB`，无长边像素封顶与缩放。
   - **#2(d) 长边 `2048px` 与多图限值**：前端 `MAX_IMAGE_DIMENSION = 2048` 曾大于 Anthropic 历史多图（`> 20` 张）`2000px` 上限（现行官方文档已放宽至 `3000px`），但工具图与 GIF 仍无 `2000px`/`8000px` 约束，且多轮累计易超 `20` 张。
   - **#2(e) 无请求级图片总量预算**：`ImageHydrationHook` 每步全量水化所有用户图与当前步工具图，`micro_prune` 永不裁剪 `Role::User` 图片（ADR-0030 §3），多轮累计会突破 `20 MB`/`32 MB`/`50 MB`/`128 MB` 请求上限。
   - **#2(f) 上游图片 400/413 无恢复**：`crates/agent-core/src/runtime/step.rs` `classify_stream_error` 仅捕获 `is_context_window_exceeded()`，图片报错直接失败且坏图留在历史导致后续轮次继续报错。
   - **#3 `supports_vision == None` 放行且无 UI 开关**：`model-catalog.generated.json` 已对全部 196 个 canonical 模型与预设模型标出明确布尔值，`None` 仅出现于目录外自定义模型；`prep.rs`、`image_hydration.rs` 与 `isActiveModelVisionBlocked` 仅拦截 `Some(false)`，且设置页 `ModelOverrideControl.tsx` 与 `model-overrides-draft.ts` 目前尚未暴露 `supportsVision` 编辑控件（UI 保存覆写时也不会保留该字段）。
   - **#8 Token 估算写死 `1600`**：`crates/context-manager/src/estimate.rs` 常量 `IMAGE_TOKEN_ESTIMATE = 1600` 忽略 `ImageRef` / `ToolImageRef` 已保存的 `width` / `height` 及 `ContextInput.protocol` / `model`。
2. **官方文档核实摘要**：
   - **Anthropic Messages API**（`platform.claude.com/docs/en/build-with-claude/vision`、`platform.claude.com/docs/en/api`）：直连单图 Base64 `10 MB`（旧版 `5 MB`）、请求体 `128 MB`（旧版 `32 MB`）、单边 `8000x8000 px`、`<= 100` 图（200k 窗口）或 `<= 600` 图（大窗口）；请求内 `> 20` 图须 `<= 3000 px`（历史为 `2000 px`）；动图 GIF 仅取第 1 帧；Token 按 `ceil(width / 28) * ceil(height / 28)` 计（旧速算 `width * height / 750`），标准档封顶 `1568 px` / `1568` tokens，Claude 4.7+ 高分档封顶 `2576 px` / `4784` tokens。
   - **Amazon Bedrock**（`docs.aws.amazon.com`、`platform.claude.com`）：单图 `3.75 MB` 原始 / `5 MB` Base64、单边 `8000 px`、单请求最多 `20` 图、总请求 `20 MB`。
   - **Google Vertex AI**（`docs.cloud.google.com/vertex-ai/generative-ai/docs/partner-models/claude`、`platform.claude.com`）：Vertex 伙伴文档仍标单图 `5 MB`（Anthropic 站点标 `10 MB`）、最多 `100` 图、管理环境总请求约 `30–32 MB`。
   - **OpenAI API**（`developers.openai.com/api/docs/guides/images-vision`、`platform.openai.com/docs/guides/images-vision`）：支持 PNG/JPEG/WEBP 与 **仅非动画 GIF**（`non-animated GIF`）；单图 `20 MB`，单请求图片载荷 `50 MB`（总请求 `512 MB`）、最多 `500`–`1500` 图；`gpt-4o`/`4.1` 等瓦片模型缩入 `2048x2048` 后短边缩至 `768px` 按 `85 + 170 * tiles(512)` 计（`detail: low` 固定 `85`），`gpt-5` 系列与 `gpt-4.1-mini/nano` 按 `32x32` patch（上限 `1536`）乘模型系数（`1.2` / `1.62` / `2.46`）计。
   - **内置其他预设**：智谱 GLM 约 `5 MB` / `6000 px`；通义 DashScope 约 `10 MB` / `16M px`；Moonshot Kimi 请求体 `100 MB` / 推荐 `4K`；OpenRouter 透传底层供应商限制（部分后端 `4–20 MB`）。

## 范围

- **做**：
  - `crates/agent-core`（严守零重依赖：禁止引入 `image` 等编解码库）：共享限制常量、`CoreError` 图片类上游错误判定辅助、`AgentRuntime` 单步流前图片错误一次性降级恢复路径。
  - `crates/provider-common`：映射各家上游图片类 HTTP `400 | 413 | 422` 错误为可识别的图片拒收错误，严格排除鉴权、限流与上下文超窗。
  - `crates/agent-runtime`：独立光栅缩放/动图首帧转换模块（使用纯 Rust 轻量特性集，不进 `agent-core`），在 `ImageHydrationHook` 实施协议感知的单图 Base64/像素限制、动图 GIF 首帧静态化、整请求图数/总字节预算及超额降级、以及流前失败重水化降级。
  - `crates/tool-fs`：`read.rs` 增补超大像素防解压缩炸弹安全上限，保持大尺寸合规图放行至水化期缩放或按决策处理。
  - `crates/context-manager`：`estimate.rs` 按水化后等效尺寸与 `ProtocolKind`（及可选模型档位）估算图片 Token，无尺寸回退 `IMAGE_TOKEN_ESTIMATE = 1600`，打通 `prepare_context` / `observe_post_model_context` / `plan_compaction` / `apply_hard_truncate_with_origin` 一致口径。
  - `docs/architecture/adr/0030-multimodal-image-attachments-and-retention.md`：按最终澄清结论同步修订并补齐机械守卫。
- **不做**：
  - 不处理 PR-C 范围（#5 `LocalFile` 同轮改写快照一致性、#6 跨步持久化水化缓存与 IPC 零大图拷贝）。
  - 除非人类明确要求同 PR 最小联动，否则不在本后端 PR 中修改纯前端设置页/输入舱 UI 排版。

## 行为规格

1. **单图限制与服务端缩放/GIF 归一（待拍板细节确定后定稿）**：
   - 给定超过目标 Provider 像素上限或 Base64 字节上限的工具读图、`ToolImageRef::Attachment` 或用户历史附件；当 `ImageHydrationHook` 水化出站时；那么按预设目标长边与字节预算等比缩放/重编码，缩放不修改用户工作区原文件与数据库内用户原始附件记录。
   - 给定多帧动图 GIF；当目标协议不支持动图（如 OpenAI）或 GIF 超像素/字节上限时；那么按决策提取第 1 帧并重编码为静态光栅图或拦截降级。
2. **整请求图片预算**：
   - 给定多轮累积的用户图与当前步工具图总张数或总 Base64 字节数超过当前协议/连接请求级预算；当 `ImageHydrationHook` 构建请求时；那么按最终决策保近退旧或二次压小，避免触发 HTTP `400`/`413`。
3. **上游图片类 `400`/`413`/`422` 流前恢复**：
   - 给定模型尚未发射任何内容块前返回上游图片类拒收错误；当 `AgentRuntime` 捕获该错误时；那么按决策执行一次性步内降级重水化（并向前端发可见告警/状态），防止会话在后续轮次持续毒化。
4. **未知模型视觉策略（`supports_vision == None`）**：
   - 给定目录外自定义模型；当用户发送图片或工具读图时；那么按最终决策放行并由上游降级兜底，或显式拦截。
5. **按尺寸与协议估算图片 Token**：
   - 给定携带非零 `(width, height)` 的 `ImageRef` 或 `ToolImageRef`；当 `context-manager` 计算估算占用时；那么按水化后等效尺寸与目标 `ProtocolKind` 计算图片 Token 并归入 `media_tokens`，无尺寸 `Image` 块回退 `1600`。

## 验收项

| id | 描述 | 检查命令 |
|---|---|---|
| A1 | `agent-core` 零重依赖守卫、常量唯一来源与循环恢复测试全绿 | `cargo test -p agent-core --test integration` |
| A2 | `provider-common` 图片错误识别与 `context-manager` 按尺寸/协议估算单测全绿 | `cargo test -p provider-common -p context-manager` |
| A3 | `agent-runtime` 缩放、GIF 归一、请求预算淘汰、上游 400 降级与 `tool-fs` 测试全绿 | `cargo test -p agent-runtime -p tool-fs` |
| A4 | ADR-0030 修订同步且全仓门禁全绿 | `python harness/bin/hx.py gate` |

## 设计要点

- **零重依赖边界**：光栅解码与缩放（如 `image` crate 关闭默认特性、仅启用 `png`/`jpeg`/`webp`/`gif`）只放在 `crates/agent-runtime`，绝不引入 `crates/agent-core`；`agent-core` 仅放共享常量、错误分类方法与循环恢复状态机。
- **水化期出站归一**：保留磁盘工作区原件与 `attachment_blobs` 原件不破坏，UI 缩略图/灯箱继续看原图，仅在 `ImageHydrationHook` 按目标协议与请求级预算做缩放/转码缓存，使同一会话跨协议切换模型时能分别按目标协议适配。
- **估计口径一致性**：`context-manager` 对大尺寸 `ImageRef`/`ToolImageRef` 按同一套目标长边压缩上限推算等效送模尺寸，使 `Estimated` 触发压缩时机贴合真实送模 Token。

## 待澄清

请拍板以下 6 项策略与产品取舍后，将 frontmatter `status` 改回 `todo`（或由我按您的决定更新 spec 并进入编码实现）：

1. **单图字节与长边像素上限（#2a, #2c, #2d）**：
   - **(1a) 单图 Base64/字节出站上限**：
     - **选项 1（推荐，按连接区分）**：`Anthropic` 官方预设单图 Base64 `<= 10 MB`（或 `5 MB`？）；`Custom` Anthropic 网关 / Bedrock / Vertex / 智谱单图 Base64 `<= 5 MB`（原始约 `<= 3.75 MiB`）；OpenAI 家族单图 `<= 20 MB`（落盘仍受 `5 MiB` 约束）。出站超限自动重编码压降。
     - **选项 2（全协议统一保守上限）**：无论直连还是中转，出站水化统一压至 Base64 `<= 5 MB`（约 `3.75 MiB` 原始），最大化兼容 Bedrock/Vertex/第三方中转站。
   - **(1b) 最大长边像素上限**：
     - **选项 1（推荐）**：出站默认长边 `<= 2048 px`（工具大图自动缩至该上限），当单请求总图数 `> 20` 时自动收紧至 `<= 2000 px`（兼顾历史 `2000px` 与现行 `3000px` 文档）。前端 `MAX_IMAGE_DIMENSION` 保持 `2048` 还是顺便改 `2000`？
     - **选项 2**：前后端与出站统一按 `<= 2000 px` 封顶（一次到位，不再区分 `<= 20` 与 `> 20` 图）。
2. **GIF 处理策略（#2b）**：
   - **选项 1（推荐，入库保真 + 出站按需首帧静态化）**：允许入库与前端保留原始 GIF 动画预览；在 `ImageHydrationHook` 送模前，若为**动图 GIF**（且目标为 OpenAI，或所有协议统一）或任意 GIF 超像素/字节上限，则提取第 1 帧并按需缩放重编码为静态 PNG/JPEG，附 `[animated GIF: first frame extracted]` 说明。
   - **选项 2（入口直接拒收动图/超限 GIF）**：上传与 `read` 工具直接拒绝多帧动图 GIF 或超限 GIF，不自动拆帧。
3. **整请求图片总量预算与历史用户图超额降级（#2e，需修订 ADR-0030）**：
   - **(3a) 请求级图片数与总字节上限**：
     - **选项 1（推荐，按预设/协议分级）**：官方 `Anthropic` 预设 `<= 100` 图且图片 Base64 总量 `<= 64 MB`；`Custom` Anthropic（兼容 Bedrock/Vertex/中转）`<= 20` 图且总量 `<= 20 MB`；`OpenAI` 家族 `<= 50` 图且总量 `<= 32 MB`。
     - **选项 2（全协议统一保守上限）**：`<= 20` 图且图片 Base64 总量 `<= 20 MB`。
   - **(3b) 超预算时对历史用户图的降级策略**：
     - **选项 1（推荐，先压缩旧图、仍超则最旧转文本占位）**：保留最新轮用户图与当前步工具图原清晰度；超出字节上限时先将较早用户图降采样重编码（如 `1024px` JPEG）；仍超图数或字节上限时，将最旧用户图在水化层转为 `[Image #N | filename: ... | omitted: request image budget exceeded]`（用户仍可用 `#N` 手动回注）。
     - **选项 2（直接按最旧优先转文本占位）**：不做二次降采样，超数/超字节直接把最旧用户图折成文本占位。
4. **未知视觉能力模型（`supports_vision == None`）策略（#3）**：
   - **选项 1（推荐，继续放行 + 依赖 #2f 自动降级）**：因目录外自定义模型可能是视觉模型且设置页 `ModelOverrideControl` 目前没有 `supportsVision` UI 开关，继续放行 `None`，若实际不支持视觉导致上游 400 则触发 #2f 自动降级并告警提示。
   - **选项 2（严格拦截 `None`）**：前后端把 `supports_vision == None` 视为不可发图（须先在设置中显式标为支持视觉）；选此项需另拆或同批补充设置页 `supportsVision` 开关（并修复 `model-overrides-draft.ts` 保存时丢弃该字段的问题）。
5. **上游图片类 `400`/`413`/`422` 自动降级范围（#2f）**：
   - **选项 1（推荐，步内无输出前降级重试 1 次 + 发告警事件）**：在首块输出前捕获上游图片拒收错误，将请求中图片降级为 `[... | omitted: upstream rejected image (...)]`（不撒谎假装看见，明确告诉模型与用户未看到图片）并步内重试 1 次；纯图无文本轮遇上游拒图时是否直接报错终止而非无图重试？
   - **选项 2（仅剥离历史图防毒化，当前轮新图被拒直接报错）**：若失败源于历史旧图则降级重试，当前轮用户新图被拒直接失败报错。
   - **附带确认**：是否需要在会话/运行时内存记忆“本轮已触发降级”或仅依赖每次步内无感重试（不改 SQLite Schema）？
6. **图片 Token 估算粒度（#8）**：
   - **选项 1（推荐，水化后尺寸 + `ProtocolKind` + 已知模型族系公式）**：Anthropic 按 `ceil(w/28)*ceil(h/28)` 封顶 `1568`（Claude 4.7+ 封顶 `4784`）；OpenAI 区分 `gpt-5`（`32x32` patch × `1.2`）/`gpt-4.1-mini/nano` 与标准 `85 + 170 * tiles(512)`；无尺寸回退 `1600`。
   - **选项 2（仅尺寸 + `ProtocolKind`，不解析模型名后缀）**：Anthropic 统一按 `ceil(w/28)*ceil(h/28)`（封顶 `1568` 或 `3136`），OpenAI 统一按 `85 + 170 * tiles`，其余偏差由步末 `LastStepUsage`（`Exact` 模式）校准。
