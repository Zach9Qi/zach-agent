---
status: todo
updated: 2026-12-13
task: T-121
---

# T-121：视觉模型能力目录（supportsVision）与附件保留期设置契约

依据 [ADR-0030](../architecture/adr/0030-multimodal-image-attachments-and-retention.md)、[ADR-0027](../architecture/adr/0027-model-catalog-and-provider-overrides.md) 与 [ADR-0029](../architecture/adr/0029-runtime-crate-split-frontend-state-and-ts-codegen.md)；与 [T-120](T-120-image-storage-and-lifecycle.md) 完全互不相交，可并行实施。

## 目标

在模型目录生成器、稀疏模型覆写与通用运行设置中落地 `supportsVision` 能力元数据与 `attachmentRetentionDays` 保留期配置，保持零 JSON `null` 与 `ts-rs` 跨端契约同步。

## 范围

- 做：
  - `runtime-config`：`AppSettingsConfig` 与 `LoadedAppSettingsConfig` 新增 `attachmentRetentionDays: u32`（默认 `30`，写盘校验 `0..=365`，磁盘加载单字段越界回落 `30` 不重置其余字段）；`CatalogModelSpec`、`ModelOverrideConfig` 与 `CatalogIndex::resolve_model_meta` 新增 `supports_vision: Option<bool>`（全部带 `#[serde(default, skip_serializing_if = "Option::is_none")]`），同步更新 `ModelOverrideConfig::is_empty()`。
  - `runtime-dto`：`ModelOverrideDto` 与 `ResolvedModelMetaDto` 新增 `supports_vision: Option<bool>`（`#[serde(default, skip_serializing_if = "Option::is_none")]` + `#[cfg_attr(feature = "ts-export", ts(optional))]`，严禁序列化 `null`），同步更新 `ModelOverrideDto::is_empty()`。
  - `scripts` 与生成产物：扩展 `scripts/model-catalog-schema.ts`、`scripts/model-catalog-sources.ts`、`scripts/model-catalog-overrides.json`、`scripts/sync-model-catalog.ts`（含对应单测 `scripts/sync-model-catalog.test.ts`），同步重生成 `crates/runtime-config/data/model-catalog.generated.json` 并运行 `bun run ipc:sync` 更新 `src/types/ipc-provider.generated.ts`。
- 不做：
  - 不修改 `crates/agent-core/`、`crates/storage-sqlite/`、`crates/tool-fs/` 或 `crates/agent-runtime/`（归并行任务 [T-120](T-120-image-storage-and-lifecycle.md) 或下游 [T-122](T-122-image-anchoring-rehydration-and-ipc.md)）。
  - 不在 `RuntimeStatusDto` 暴露 `attachmentRetentionDays` 或新增 Tauri IPC 命令（归 [T-122](T-122-image-anchoring-rehydration-and-ipc.md)）。
  - 不修改前端业务页面组件（归 [T-123](T-123-chat-image-composer-and-reference-ui.md)）。

## 行为规格

1. **附件保留期设置与单字段容错（`runtime-config`）**：
   - 导出常量 `DEFAULT_ATTACHMENT_RETENTION_DAYS: u32 = 30`、`MAX_ATTACHMENT_RETENTION_DAYS: u32 = 365` 与校验函数 `validate_attachment_retention_days(raw: u32) -> Result<u32, IpcError>`（`0` 表示永久保留，`> 365` 返回 `InvalidInput`）。
   - `LoadedAppSettingsConfig` 与 `sanitize_loaded_settings_bounds` 对磁盘中越界、负数或非整数的 `attachmentRetentionDays` 仅单字段回落 `30`，不得连带重置 `maxSteps`、`reasoningEffort`、`terminalShell`、`autoCompactEnabled`、`autoCompactThresholdPercent` 等同文件其余有效字段。
2. **模型视觉能力采集与省略语义（`scripts` + `runtime-config`）**：
   - `scripts/model-catalog-sources.ts` 从 `models.dev` `modalities.input` 与 OpenRouter `architecture.input_modalities` 判定视觉输入能力：输入模态数组存在且含 `"image"`（大小写不敏感）时写 `supportsVision: true`；输入模态数组存在且非空但不含 `"image"` 时写 `supportsVision: false`；缺少输入模态数组时省略 `supportsVision`（绝不误写 `false`，也绝不输出 JSON `null`）。
   - `scripts/model-catalog-overrides.json` 与 `CatalogOverridesFile` 支持按预设或 canonical 覆盖 `supportsVision`；目录解析 `resolve_model_meta` 按既定 L1 用户 `ModelOverrideConfig` > L2 目录精确/裸名匹配 > L3 未知（`None`）优先级合并 `supports_vision`。
3. **DTO 判空与零 JSON `null`（`runtime-dto` + `ts-rs`）**：
   - `ModelOverrideDto::is_empty()` 与 `ModelOverrideConfig::is_empty()` 均检查 `self.supports_vision.is_none()`，确保仅覆写 `supportsVision: false` 或 `true` 时不会被判空丢弃。
   - `ResolvedModelMetaDto` 与 `ModelOverrideDto` 在 `supports_vision == None` 时完全省略该键（通过 `ipc_contract` 的 `assert_no_json_null`），且 `src/types/ipc-provider.generated.ts` 生成 `supportsVision?: boolean`（`<= 500` 行）。

## 验收项

遵循 [测试策略](../quality/testing-strategy.md) 单一归属层原则：

| # | 验收标准 | 检验方式 |
|---|---|---|
| 1 | `attachmentRetentionDays` 边界校验（`0`、`30`、`365` 通过，`366` 拒绝）、磁盘单字段越界容错、`supportsVision` 目录合并优先级与仅设 `supportsVision: false` 时 `ModelOverrideConfig::is_empty() == false` 通过 | `cargo test -p runtime-config` |
| 2 | `ModelOverrideDto::is_empty()`、零 JSON `null` 序列化与 `ts-export` 契约全绿 | `cargo test -p runtime-dto --features ts-export`; `bun run ipc:check` |
| 3 | 目录生成器单测（`models.dev` / OpenRouter 含图、纯文本、缺模态三态）与目录同步校验通过 | `bun test scripts/sync-model-catalog.test.ts`; `bun run catalog:check` |
| 4 | 依赖白名单（`runtime-dto` / `runtime-config` 不新增白名单外依赖）与门禁全绿 | `cargo test -p zach-agent --test integration workspace_layering`; `cargo test -p zach-agent --test integration ipc_contract`; `python harness/bin/hx.py gate` |

## 设计要点

- 严控单 PR 生产代码 `<= 500` 行、变更文件 `<= 15` 个，不向 `runtime-dto` 或 `runtime-config` 添加任何白名单外依赖。
- 若离线环境无法实时拉取远端 `models.dev`/OpenRouter，确保离线测试与 `catalog:check` 路径及本地快照转换逻辑明确可验证；若联网可用则直接运行 `bun run catalog:sync` 更新 `crates/runtime-config/data/model-catalog.generated.json`。

## 待澄清

无。
