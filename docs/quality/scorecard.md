---
status: active
updated: 2026-12-12
---

# 质量评分

每个里程碑结束时更新一次。评分要有依据（测试覆盖、近期缺陷、审查意见），给不出依据的写“未评估”。

| 模块 | 评分 A–D | 依据 | 下一步 |
|---|---|---|---|
| harness | A | 12 条机械规则（`G-01`～`G-12`）与 M2 前收尾守卫（`H-050`～`H-056`、`D-002`）100% 落地，`arch-baseline.json`、`test-waivers.json` 与 `harness-backlog.md` 均已清零；Python 与 `.pi` 扩展自测全绿，CI 按域分流 | M2 里程碑期间继续遵循“同类缺口出现 ≥ 2 次再补守卫”原则按需记入 `harness-backlog.md` |
| 前端 | A | 已落地 `shared`/`dev-only` 分层、hooks 窄端口解耦与 `tauri-mock-core.ts` 单核合并，清零死导出/死 Token 与锁类名脆测（`D-004` 已销号），并补齐真实 Tauri 窗口 Smoke 闭环（`D-001` 已销号），`design-guard`/`arch-guard` 零未豁免违规 | 推进 M2 插件面板与双平台手动冒烟 |
| Rust 后端 | A | 15 个 workspace crate（含无头 `crates/agent-runtime` 与 `crates/context-manager`），`src-tauri` 回归纯桌面薄壳，SQLite 升至 Schema v7（显式 `turn_outcomes`、文件快照与压缩检查点），5 个巨型集成测试拆解完毕、三协议共享 HTTP Mock 夹具已收口（`D-005` 已销号）且零生产 `too_many_lines` 豁免 | 择机推进 PowerShell 专用词法器（`D-006`）与双平台手动冒烟 |

评分含义：A 测试完整、近期无缺陷；B 主要路径有测试；C 测试薄弱或近期有回归；D 没有测试或已知严重问题。
