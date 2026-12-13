---
status: accepted
updated: 2026-12-13
---

# ADR-0027 自动生成内嵌模型目录、单模型稀疏覆写与微美元计费契约

演进 [ADR-0021](0021-config-file-split-and-provider-presets.md) 与 [ADR-0025](0025-context-management-and-compaction.md)；调研实测数据见 [2026-12-model-catalog-and-pricing-research.md](../../archive/2026-12-model-catalog-and-pricing-research.md)。

## 背景

1. 各厂商 `/v1/models` 端点未统一返回上下文窗口与计费单价（OpenAI 均无、Anthropic 与 DeepSeek 有窗口无单价、智谱与通义兼容模式无列模型接口）。
2. `crates/agent-core/src/context_budget.rs` 的手写静态模型族表已落后于现役模型（1M 上下文新世代均被误判为 200k/128k 或回落 32,768），且缺少展示名、最大输出与单价元数据。
3. `providers.json` 的 `modelContextWindows: BTreeMap<String, u64>` 仅承接窗口单字段，无法扩展至单模型展示名、输出上限与自定义单价，也不适合把全量模型目录复制落盘。
4. 人类于 2026-12-11 拍板三条边界：`modelContextWindows` 按“发布前不做兼容”直接升级为 `modelOverrides`；计费统一使用 USD 口径；首版仅采用脚本自动生成 + 编译内嵌静态快照，不做后台静默联网拉取。

## 决策

### 1. 自动生成工具链与编译内嵌静态快照

- **数据源与脚本**：新增 `scripts/sync-model-catalog.ts`（`package.json` 登记 `catalog:sync` / `catalog:check`），以 `models.dev/api.json` 为主源、`openrouter.ai/api/v1/models` 为 OpenRouter 预设补充源（过滤 `:batch` 非实时模型与负价占位），辅以可选本地纠偏文件 `scripts/model-catalog-overrides.json`。
- **裁剪与归一口径**：仅抽取本项目 7 个内置预设（`anthropic`/`openai`/`deepseek`/`openrouter`/`moonshot`→`moonshotai-cn`/`zhipu`→`zhipuai`/`dashscope`→`alibaba-cn`）与 1 份跨厂商 `canonical` 兜底索引（按原生厂商优先级建表，避免转售网关覆盖原生定价）。所有价格归一化为 USD / 1M tokens；将 `cost.tiers`、`cost.context_over_200k` 与 OpenRouter `pricing.overrides` 统一规约为升序 `contextTiers`。
- **内嵌产物与落点**：脚本输出确定性单行 JSON 至 `crates/runtime-config/data/model-catalog.generated.json`。由 `crates/runtime-config/src/model_catalog.rs` 经 `include_str!` 编译内嵌并以 `OnceLock<CatalogIndex>` 惰性初始化。目录留在 `runtime-config`，不进入微内核 `agent-core`（`agent-core` 仅保留默认窗口常量 `DEFAULT_CONTEXT_WINDOW_TOKENS = 200_000` 与纯预算公式，不再维护手写模糊前缀族表）。

### 2. Provider 稀疏覆写结构（目录与用户配置分离）

- `providers.json` 的 `syncedModels` / `customModels` 保持 `Vec<String>`，不落盘目录快照。
- `ProviderProfileConfig` 删除 `model_context_windows: BTreeMap<String, u64>`，改为稀疏覆写表 `model_overrides: BTreeMap<String, ModelOverrideConfig>`（空 map 与全空覆写条目均自动剔除不落盘）：
  - `context_window: Option<u64>`（`1_024..=10_000_000`）
  - `max_output_tokens: Option<u64>`（`1..=2_000_000`）
  - `pricing: Option<FlatModelPricingConfig>`（仅 4 项平面单价 `inputPerMillion`、`outputPerMillion`、`cacheReadPerMillion?`、`cacheWritePerMillion?`，要求有限且 `0.0..=100_000.0`，不暴露复杂阶梯）
- 2026-12-13 修订：全局移除模型 `displayName`（界面统一直接展示模型 ID），且 `supportsVision` 仅依赖上游目录数据同步，不支持在 `modelOverrides` 中手工覆写。
- 非法键值、归一化重复模型键或磁盘遗留旧 `modelContextWindows` / `displayName` / `supportsVision`（覆写位）字段时，写盘返回 `INVALID_INPUT`，加载整文件回退空默认配置。

### 3. 服务商无关精确匹配与前端只读下发（2026-12-13 修订）

`CatalogIndex::resolve_model_meta(model_id, override_cfg)` 完全忽略服务商预设与协议，按字段独立合并（如仅覆写窗口时仍自动继承目录最大输出、价格与视觉能力），且彻底移除 `MetadataSource` 来源区分标签与字段：

1. **L1（用户覆写）**：`profile.model_overrides.get(model_id)`（仅覆盖 `context_window`、`max_output_tokens`、`pricing`）。
2. **L2（精确模型名目录）**：按模型名本身做大小写不敏感精确匹配，兼容带 `厂商/` 前缀的模型 ID（如 `anthropic/claude-fable-5` 取斜杠后裸名精确查表）。查表顺序为：原生 `canonical` 精确/裸名 > 合并预设完整键 > 合并预设剥离 `厂商/` 后的精确裸名（原生预设优先于聚合转售桶 `openrouter` / `dashscope`）。**不做日期/标签剥离，也不做老模型族模糊前缀猜测**。`supports_vision` 严格取自目录输入模态推断（`true` / `false` / 省略）。
3. **L3（保底默认）**：未命中时 `context_window = 200_000`（`DEFAULT_CONTEXT_WINDOW_TOKENS`），`max_output_tokens = None`，`pricing = None`，`supports_vision = None`。

- **IPC 契约（零新增命令）**：
  - `ResolvedModelMetaDto` 仅携带 `contextWindow`、`maxOutputTokens?`、`pricing?`、`supportsVision?`，不再包含 `displayName`、`MetadataSource`、`contextWindowSource` 与 `pricingSource`。
  - `ProviderProfileDto` 保留 `modelOverrides` 与只读 `resolvedModels: Record<string, ResolvedModelMetaDto>`（覆盖 `syncedModels ∪ customModels`）。
  - `SaveProviderProfileInput` 保留 `modelOverrides`；`SyncProviderModelsResult` 保留只读 `resolvedModels: Record<string, ResolvedModelMetaDto>`。
  - `context_support::resolve_window_and_anthropic_output` 改用服务商无关的 `resolve_model_meta`；Anthropic 输出上限按单模型覆写 > Profile 级 `max_output_tokens` > 默认档位解析并受窗口预算封顶。

### 4. 单步微美元计费原语（供后续计费批次复用）

- `calculate_step_cost_micro_usd(pricing, usage) -> Option<u64>` 以整数微美元（`1 USD = 1_000_000`，精度 `\$0.000001`）结算单步费用：
  - 对齐 `agent-core::TokenUsage` 既有口径（`input_tokens` 含缓存读写，`output_tokens` 含推理），先算 `uncached_input = input_tokens.saturating_sub(cache_read + cache_write)` 防止缓存重复扣费；
  - 按本次 `input_tokens` 严格大于 `above_input_tokens` 命中最高 `context_tiers` 档位；
  - 内部以 `u128` pico-USD 累加后四舍五入，零浮点累加漂移。后续会话计费批次将在单步与压缩结束时锁存 `cost_micro_usd` 至 SQLite。

## 备选方案与放弃原因

- **把模型规格全部写入 `providers.json` 的模型对象数组**：OpenRouter 同步 400+ 模型会膨胀配置文件、锁死旧价，且 `refresh_provider_models` 易与用户手工覆写冲突。
- **把内嵌目录放进 `crates/agent-core`**：微内核不应包含商业服务商实体与 160 KB 静态目录；`ContextInput` 已支持由上层注入 `max_context_tokens`。
- **生成 Rust 源码文件替代 JSON**：拉慢 `rustc` 增量编译，且未来如需叠加运行时缓存文件仍需 JSON 反序列化。
- **使用 LiteLLM JSON 作为主源**：缺少规范展示名，存在大量云转售副本，且缺少国内直连站区分。

## 后果（好的和坏的）

- **好**：7 个预设现役模型与中转站模型自动获得精确 1M/1.05M 窗口、定价与视觉能力；前端零目录副本与零新增 IPC 权限；后续纯 UI 上下文展示与会话计费批次可直接消费既有契约与计费原语。
- **坏**：升级后含旧 `modelContextWindows` 字段的 `providers.json` 会按“发布前不做兼容”规则回退默认，用户需重新保存配置；目录价格随脚本重新生成与发版更新，非实时自动拉取。

## 如何机械地守住这个决策

- `crates/runtime-config/src/tests/model_catalog.rs`：锁死内嵌 `model-catalog.generated.json` 严格反序列化、7 个预设非空与全部 `default_models` 精确命中、所有价格非负有限与窗口合法、服务商无关精确匹配与 `厂商/` 前缀兼容、拒绝模糊猜测并回退 200k 默认值、字段级覆写合并，以及缓存扣除与长上下文阶梯的整数微美元计费结果。
- `crates/agent-runtime/src/tests/provider_config.rs` 与 `crates/agent-runtime/src/runtime/tests.rs`：锁死 `modelOverrides` 读写往返、空条目剔除、非法值/旧字段拒绝回退默认与 `resolvedModels` 透传。
- `src-tauri/tests/ipc_contract/{dto_wire,golden_domains}.rs` 与 `src/test/ipc-golden-contract.test.ts`：双向锁死 `ProviderProfileDto`、`SaveProviderProfileInput`、`SyncProviderModelsResult` 的精确 `camelCase` 键集合与黄金 JSON 一致性。
- `tsconfig.node.json`、`eslint.config.js` 与 `bun run catalog:check`：确保 `scripts/sync-model-catalog.ts` 受严格 TypeScript / ESLint 检查且生成逻辑幂等。
