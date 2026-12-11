---
status: accepted
updated: 2026-12-11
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
- **内嵌产物与落点**：脚本输出确定性单行 JSON 至 `crates/agent-runtime/data/model-catalog.generated.json`（实测 541 预设模型 + 198 canonical 模型，163,345 字节）。由 `crates/agent-runtime/src/model_catalog.rs` 经 `include_str!` 编译内嵌并以 `OnceLock<CatalogIndex>` 惰性初始化。目录留在无头组合根 `agent-runtime`，不进入微内核 `agent-core`（`agent-core` 仅公开 `normalize_catalog_model_key` 与 `lookup_model_context_window` 供兜底复用）。

### 2. Provider 稀疏覆写结构（目录与用户配置分离）

- `providers.json` 的 `syncedModels` / `customModels` 保持 `Vec<String>`，不落盘目录快照。
- `ProviderProfileConfig` 删除 `model_context_windows: BTreeMap<String, u64>`，改为稀疏覆写表 `model_overrides: BTreeMap<String, ModelOverrideConfig>`（空 map 与全空覆写条目均自动剔除不落盘）：
  - `display_name: Option<String>`（trim 后 `1..=160` 字符、无控制字符）
  - `context_window: Option<u64>`（`1_024..=10_000_000`）
  - `max_output_tokens: Option<u64>`（`1..=2_000_000`）
  - `pricing: Option<FlatModelPricingConfig>`（仅 4 项平面单价 `inputPerMillion`、`outputPerMillion`、`cacheReadPerMillion?`、`cacheWritePerMillion?`，要求有限且 `0.0..=100_000.0`，不暴露复杂阶梯）
- 非法键值、归一化重复模型键或磁盘遗留旧 `modelContextWindows` 字段时，写盘返回 `INVALID_INPUT`，加载整文件回退空默认配置。

### 3. 四级字段级合并解析与前端只读下发

`CatalogIndex::resolve_model_meta(preset, protocol, model_id, override_cfg)` 按字段独立合并（如仅覆写窗口时仍自动继承目录展示名、最大输出与价格）：

1. **L1（用户覆写）**：`profile.model_overrides.get(model_id)` → `source = override`。
2. **L2（预设目录）**：非 `custom` 预设按精确键 → 忽略大小写 → 同预设归一化键查 `catalog.presets[preset]` → `source = catalog`。
3. **L3（跨厂商 / 老模型族表兜底）**：L2 未命中或 `preset == custom` 时，查 `catalog.canonical`（精确小写 → `normalize_catalog_model_key`）→ `source = catalog_inferred`；若仍无窗口，再查 `agent_core::lookup_model_context_window`（命中旧型号族表仍标 `catalog_inferred`，不猜价）。
4. **L4（保底）**：`context_window = 32_768`（`source = default`），`pricing = None`。

- **IPC 契约（零新增命令）**：
  - `ProviderProfileDto` 将 `modelContextWindows` 替换为 `modelOverrides`，新增只读 `resolvedModels: Record<string, ResolvedModelMetaDto>`（覆盖 `syncedModels ∪ customModels`）。
  - `SaveProviderProfileInput` 将 `modelContextWindows` 替换为 `modelOverrides`。
  - `SyncProviderModelsResult` 新增只读 `resolvedModels: Record<string, ResolvedModelMetaDto>`。
  - `context_support::resolve_window_and_anthropic_output` 改用 `resolve_model_meta`；Anthropic 输出上限按单模型覆写 > Profile 级 `max_output_tokens` > 默认档位解析并受窗口预算封顶。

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

- **好**：7 个预设现役模型与中转站模型自动获得精确 1M/1.05M 窗口、展示名与定价；前端零目录副本与零新增 IPC 权限；后续纯 UI 上下文展示与会话计费批次可直接消费既有契约与计费原语。
- **坏**：升级后含旧 `modelContextWindows` 字段的 `providers.json` 会按“发布前不做兼容”规则回退默认，用户需重新保存配置；目录价格随脚本重新生成与发版更新，非实时自动拉取。

## 如何机械地守住这个决策

- `crates/agent-runtime/src/tests/model_catalog.rs`：锁死内嵌 `model-catalog.generated.json` 严格反序列化、7 个预设非空与全部 `default_models` 精确命中、所有价格非负有限与窗口合法、四级字段合并优先级、老模型族表回退，以及缓存扣除与长上下文阶梯的整数微美元计费结果。
- `crates/agent-runtime/src/tests/provider_config.rs` 与 `crates/agent-runtime/src/runtime/tests.rs`：锁死 `modelOverrides` 读写往返、空条目剔除、非法值/旧字段拒绝回退默认与 `resolvedModels` 透传。
- `src-tauri/tests/ipc_contract/{dto_wire,golden_domains}.rs` 与 `src/test/ipc-golden-contract.test.ts`：双向锁死 `ProviderProfileDto`、`SaveProviderProfileInput`、`SyncProviderModelsResult` 的精确 `camelCase` 键集合与黄金 JSON 一致性。
- `tsconfig.node.json`、`eslint.config.js` 与 `bun run catalog:check`：确保 `scripts/sync-model-catalog.ts` 受严格 TypeScript / ESLint 检查且生成逻辑幂等。
