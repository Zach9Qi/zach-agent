---
status: draft
updated: 2026-12-11
---

# 模型元数据自动生成、Provider 结构设计与计费接入方案

结论：采用「**自动生成内建目录（`models.dev` 主源 + OpenRouter 辅源）与用户配置分离**」架构。`providers.json` 仅存用户模型 ID 列表与稀疏覆写 `modelOverrides`（取代 `modelContextWindows`），由 `crates/agent-runtime` 统一执行四级字段合并解析，经 `ProviderProfileDto.resolvedModels` 下发前端；后续计费在单步结束时按 `cost_micro_usd` 锁存入 Trace，零重复查表、零前后端漂移。

## 1. 主流模型价格与上下文获取现状（2026-12-11 实测）

各厂商 `/v1/models` 响应无统一标准，且原生厂商均不在该端点返回单价：

| 来源 | 上下文窗口 | 最大输出 | 价格 / 缓存价 | 现状与局限 |
|---|---|---|---|---|
| OpenAI `/v1/models` | 无 | 无 | 无 | 仅返回 `id`/`object`/`created`/`owned_by` |
| Anthropic `/v1/models` | `max_input_tokens` | `max_tokens` | 无 | 有 `display_name` 与窗口，无价格 |
| DeepSeek `/models` | `context_window` | `max_output_tokens` | 无 | 有窗口与名称，价格含峰谷与缓存，无 API |
| 智谱 / 通义兼容模式 | 无列模型接口 | 无 | 无 | 现由 `provider_presets.rs` 手写 `default_models` |
| OpenRouter `/api/v1/models` | `context_length` | `top_provider.max_completion_tokens` | `pricing.*`（USD/token） | 公开免鉴权，464 模型 / 922 KB，仅为 OpenRouter 路由价 |

三大主流开源聚合数据源实测对比（2026-12-11 直连拉取分析）：

| 数据源 | 规模与体积 | 计价口径 | 对本项目 7 个预设的覆盖 | 结论 |
|---|---|---|---|---|
| **`models.dev/api.json`**（OpenCode 维护） | 330 服务商 / 10,091 模型 / 6.9 MB | 统一 USD / 1M tokens（国内站已折算） | 7/7 精准对应，含 `display_name`、`limit`、`cost.{input,output,cache_read,cache_write,tiers}` | **选为主源** |
| **`openrouter.ai/api/v1/models`** | 464 模型 / 922 KB | USD / token 字符串 | 比 `models.dev["openrouter"]` 多 101 个最新模型与 `:batch` 变体 | **选为 OpenRouter 辅源** |
| **LiteLLM `model_prices_and_context_window.json`** | 7,496 条 / 5.58 MB | USD / token | 扁平 key 含大量 Bedrock/Vertex/Fal 副本；无规范展示名；缺 `zhipu`；OpenRouter 仅 21 条 | 不选用 |

`models.dev` 与 `zach-agent` 现有 7 个预设精确映射（实测 2026-12-11）：

| 本项目 `preset` | `models.dev` ID | 对话模型数 | 价格覆盖 | 窗口覆盖 | 备注 |
|---|---|---|---|---|---|
| `anthropic` | `anthropic` | 16 | 16/16 | 16/16 | 含 1M 窗口与 `tiers` |
| `openai` | `openai` | 42 | 42/42 | 42/42 | 含 1.05M 与 >272k `tiers` |
| `deepseek` | `deepseek` | 4 | 4/4 | 4/4 | 含 `cache_read` |
| `openrouter` | `openrouter` + 实时接口补齐 | 468 | 465/468 | 468/468 | 实时接口补齐 101 条 |
| `moonshot` | `moonshotai-cn` | 6 | 6/6 | 6/6 | 匹配 `api.moonshot.cn` |
| `zhipu` | `zhipuai` | 19 | 19/19 | 19/19 | 覆盖现存 `glm-5.4` 与 >32k 阶梯 |
| `dashscope` | `alibaba-cn` | 73 | 72/73 | 73/73 | 覆盖 `qwen4-max`/`qwen3.7-plus`/`qwen3.8-flash` |

业界成熟工具（OpenCode、`pi-ai`）的共性实践是「脚本从 `models.dev` + OpenRouter 拉取裁剪 → 生成仓库内静态快照 → 编译内嵌保证离线可用 → 用户配置只存稀疏覆写」。

## 2. 现有代码缺口

1. `crates/agent-core/src/context_budget.rs:143-249` 手写静态模型族表已严重滞后：将所有 `claude-*` 写死 200k、`deepseek-*` 写死 128k，且缺失 `glm-5*`/`qwen4*`/`gpt-6*`/`kimi-k3*`，未知模型一律回落 `32_768`。
2. `crates/agent-runtime/src/provider_config.rs:125` 的 `ProviderProfileConfig` 仅预留了 `model_context_windows: BTreeMap<String, u64>`，缺少展示名、最大输出与价格覆写槽位；若继续按字段平铺多个 `BTreeMap` 会造成配置割裂。
3. `crates/agent-runtime/src/dto/provider.rs:158-174` 未下发解析后的模型元数据，前端模型切换器与设置页弹窗无法展示上下文上限与单价。

## 3. 最简最优方案

### 3.1 自动生成工具链与内嵌产物

- **生成脚本**：新增 `scripts/sync-model-catalog.ts`（`package.json` 挂 `"catalog:sync": "bun run scripts/sync-model-catalog.ts"`），零新增外部依赖，支持 `--check` 校验与可选本地补丁 `scripts/model-catalog-overrides.json`（上游价格有误时即时纠偏）。
- **裁剪与归一化规则**：
  - 仅抽取 7 个内置预设（628 模型）+ 1 份跨厂商 `canonical` 兜底索引（按原生厂商优先级 `anthropic > openai > google > deepseek > moonshotai-cn > zhipuai > minimax-cn > xai > mistral > alibaba-cn` 建表，共 198 模型，避免阿里云转售 `glm-5.4`/`deepseek-v4-pro`/`kimi-k3` 覆盖原生价格）。
  - 丢弃 `description`/`benchmarks`/`open_weights` 等 18 个非必要字段，仅保留 `displayName`、`contextWindow`、`maxOutputTokens`、`pricing`（含 `contextTiers`）。
  - 统一价格单位为 USD / 1M tokens；将 `models.dev` 的 `cost.tiers`、`cost.context_over_200k` 与 OpenRouter 的 `pricing.overrides` 归一为升序 `contextTiers`。
- **产物落点**：输出确定性排序的 `crates/agent-runtime/data/model-catalog.generated.json`（实测紧凑态 **183.9 KB**，gzip **17.9 KB**，较原始 6.9 MB 裁剪 97.3%）。
- **加载方式**：`crates/agent-runtime/src/model_catalog.rs` 用 `include_str!` 编译内嵌 + `OnceLock<ModelCatalog>` 惰性反序列化（< 1 ms）。选择 JSON 而非生成 `.rs` 源码的原因：不拉慢 `rustc` 增量编译，Git diff 可读，且后续若新增运行时在线缓存文件（`app_data_dir/model-catalog-cache.json`）可直接复用同一 Schema。
- **不放入 `crates/agent-core`**：`agent-core` 是不含商业实体与大静态表的微内核，`ContextInput` 已通过 `max_context_tokens` / `max_output_tokens` 由上层注入。`agent-runtime` 作为无头组合根统一持有目录与计费函数，`agent-core::context_budget` 仅保留预算公式与默认回落值。

### 3.2 Provider 与模型数据结构设计

核心约束：**目录知识与用户配置彻底分离**。`providers.json` 的 `syncedModels` / `customModels` 保持 `Vec<String>`，绝不把目录快照拷进用户配置（避免 OpenRouter 468 模型膨胀配置、锁死旧价格、或 `refresh_provider_models` 冲掉用户手工设置）。

1. **`providers.json`（`ProviderProfileConfig`）收敛为稀疏覆写表**（发布前不做旧字段兼容，直接替换 `modelContextWindows`）：

```rust
pub struct ProviderProfileConfig {
    pub id: String,
    pub name: String,
    pub preset: ProviderPresetIdDto,
    pub custom: Option<CustomConnectionConfig>,
    pub max_output_tokens: Option<u32>, // 现有 Anthropic Profile 级覆盖，保持兼容或低于单模型覆盖
    pub synced_models: Vec<String>,
    pub custom_models: Vec<String>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub model_overrides: BTreeMap<String, ModelOverrideConfig>,
}

pub struct ModelOverrideConfig {
    pub display_name: Option<String>,
    pub context_window: Option<u64>,           // 1_024..=10_000_000
    pub max_output_tokens: Option<u64>,        // 1..=1_000_000
    pub pricing: Option<FlatModelPricingDto>,  // 用户手配仅 4 项平面单价，不暴露复杂阶梯
}
```

2. **目录与 IPC 共享数据结构（USD / 1M tokens，校验 `is_finite() && >= 0.0`）**：

```rust
pub struct ModelPricingDto {
    pub input_per_million: f64,
    pub output_per_million: f64,
    pub cache_read_per_million: Option<f64>,
    pub cache_write_per_million: Option<f64>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub context_tiers: Vec<ContextPricingTierDto>, // above_input_tokens + 4 项单价
}

pub struct ResolvedModelMetaDto {
    pub display_name: Option<String>,
    pub context_window: u64,
    pub context_window_source: MetadataSourceDto, // override | catalog | catalog_inferred | default
    pub max_output_tokens: Option<u64>,
    pub pricing: Option<ModelPricingDto>,
    pub pricing_source: Option<MetadataSourceDto>,
}
```

3. **四级字段级合并解析 `resolve_model_meta(profile, model_id)`**（单字段覆盖，如仅改窗口仍继承目录价格）：
   - L1：用户覆写 `profile.model_overrides.get(model_id)`（`source = override`）。
   - L2：内置预设精确匹配 `catalog.presets[profile.preset][model_id]`（未命中则在同预设内做小写/去日期后缀匹配；`source = catalog`）。
   - L3：`custom` 自定义连接/中转站按 `normalize_model_id(model_id)` 查 `catalog.canonical`（`source = catalog_inferred`，提示用户该价为原生参考价而非中转站实际倍率）。
   - L4：兜底 `context_window = 32_768`（`source = default`），`pricing = None`（绝不猜价）。

4. **下发前端（零新增 IPC 命令、零前端目录副本）**：
   - `ProviderProfileDto` 将 `modelContextWindows` 替换为 `modelOverrides`，并附带只读 `resolvedModels: Record<string, ResolvedModelMetaDto>`（仅涵盖该 Profile 的 `syncedModels ∪ customModels`）。
   - `SyncProviderModelsResult` 同步附带 `resolvedModels`，使设置弹窗同步完尚未保存时即可预览上下文上限与单价。

### 3.3 承接「上下文上限显示」与「会话计费」

- **上下文上限显示（无需改 SQLite Schema）**：
  - `crates/agent-runtime/src/runtime/context_support.rs:69` 改调 `model_catalog::resolve_model_meta`，既有 `ContextStatusPopover` 的 `usedTokens / windowTokens` 与自动压缩阈值立即切换为精确上限（如 1M）。
  - 前端 `ModelSwitcherRow` 与 `ModelContextWindowButton` 直接消费 `profile.resolvedModels[model]` 展示紧凑窗口（如 `1M` / `200k`），并用字重/颜色区分目录默认与手工覆写。
- **会话计费（后续独立批次，仅增 1 个整数列）**：
  - **对齐既有 TokenUsage 口径**：`crates/agent-core/src/ir.rs:271` 及三协议 SSE 已将 `input_tokens` 归一化为**总输入（含缓存读写）**、`output_tokens` 为**总输出（含推理）**。单步计费必须先扣除缓存部分防止重复扣费：
    - `uncached_input = input_tokens.saturating_sub(cache_read + cache_write)`
    - 按本次 `input_tokens` 命中最高 `context_tiers`（若无则用基础价）
    - `cost_usd = (uncached_input * p_in + cache_read * p_cr.unwrap_or(p_in) + cache_write * p_cw.unwrap_or(p_in) + output_tokens * p_out) / 1_000_000`
  - **单步锁存而非历史重算**：同一会话允许跨 Profile / 跨模型续聊，且官方会调价。在 `ModelCompleted` 与压缩完成时按当次 `(profile, model, usage)` 结算，以整数 **`cost_micro_usd: Option<u64>`**（`1 USD = 1_000_000`，精度 `$0.000001`，与 SQLite 全整数列风格一致、无浮点求和漂移）存入 `TraceEntry`（Schema v7 → v8，`traces` 表新增 `cost_micro_usd INTEGER NULL`）及 `CompactionDetails`。
  - 会话总费用 = 所有已结束步骤与压缩记录的 `cost_micro_usd` 之和，直接接入 `SessionMetricsBar`（「耗时 | tok/s | 缓存命中 | 费用 | 上下文」）；存在未定价步骤时在 tooltip 标明仅统计已定价步骤。

## 4. 分批实施路径与待确认项

建议按「后端/IPC 与纯 UI 拆 PR」分三批推进：

1. **批 1（medium，后端与生成工具）**：`scripts/sync-model-catalog.ts` + `model-catalog.generated.json` + `agent-runtime::model_catalog` + `modelOverrides` / `resolvedModels` 契约 + `context_support` 切换 + 最小前端编译适配。
2. **批 2（medium，纯 UI）**：模型切换器上下文上限标签、设置页模型列表生效窗口/参考单价展示与单模型覆写编辑（上下文 + 自定义单价）。
3. **批 3（high 契约 + 纯 UI 拆 2 个 PR）**：单步/压缩 `cost_micro_usd` 结算与 SQLite v8 落盘 + `SessionMetricsBar` 与 `StepTimeline` 费用展示。

**待人类确认**：
1. `providers.json` 的 `modelContextWindows` 按「发布前不做兼容」直接替换为 `modelOverrides`（现有手工窗口设置需重填），是否确认？
2. 首版计费展示统一使用 USD（如 `$0.012`），不引入实时汇率换算 CNY，是否确认？
3. 首版仅做「脚本自动生成 + 编译内嵌静态快照」（可加 GitHub Actions 周更 PR），暂不做客户端后台自动联网热更新目录，是否确认？
