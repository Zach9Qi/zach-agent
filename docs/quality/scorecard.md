---
status: active
updated: 2026-12-15
---

# 质量评分

每个里程碑结束时更新一次。评分要有依据（测试覆盖、近期缺陷、审查意见），给不出依据的写“未评估”。

| 模块 | 评分 A–D | 依据 | 下一步 |
|---|---|---|---|
| harness | A | 15 条机械规则（`G-01`～`G-15`）与 `H-069`～`H-071` 控件节奏及未声明语义色守卫全部落地，`crates/prompt-kit/` 已纳入测试红区保护，`arch-baseline.json` 与 `test-waivers.json` 均已清零；Python / `.pi` 自测全绿，CI 按域分流 | 按“同类缺口出现 ≥ 2 次再补守卫”跟踪 `harness-backlog.md` 剩余 6 条待观察项 |
| 前端 | A | 已落地多模态单轨 `attachment://` 图片交互与灯箱、默认模型/思考设置、指令与技能设置页、生效提示词预览与延长缓存保留 UI；`design-guard`（含 `H-071`）、`control-rhythm`（`G-15`）与 `arch-guard` 零未豁免违规，`frontend-hygiene` 零死导出/死 Token | 推进 M2 插件面板与双平台手动冒烟，关注 `tauri-mock`（1940/2000 行）与 `e2e`（2889/2950 行）测试预算余量 |
| Rust 后端 | A | 18 个 workspace crate（含纯 Rust `crates/prompt-kit`、无头 `crates/agent-runtime`、`crates/context-manager`、`crates/runtime-dto`、`crates/runtime-config`），SQLite 升至 Schema v14，完成单轨 SHA-256 媒体去重、Prompt Caching 双段前缀 / Forked 压缩重构与 PowerShell 专用词法器高危基线复核（`D-006` 已销号，全仓在册技术债清零），`ts-rs` 契约自动生成全绿且零生产 `too_many_lines` 豁免 | 推进官方原子工具 / M2 插件体系并完成双平台手动冒烟 |

评分含义：A 测试完整、近期无缺陷；B 主要路径有测试；C 测试薄弱或近期有回归；D 没有测试或已知严重问题。
