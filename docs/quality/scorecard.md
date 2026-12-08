---
status: active
updated: 2026-12-08
---

# 质量评分

每个里程碑结束时更新一次。评分要有依据（测试覆盖、近期缺陷、审查意见），给不出依据的写“未评估”。

| 模块 | 评分 A–D | 依据 | 下一步 |
|---|---|---|---|
| harness | B | 6 个 Python 测试文件 105 项自测 + `.pi/extensions/hx/index.test.ts` 25 项（共 130 项）全绿；已完成 ADR-0016 v3.1/v3.2 轻量化、CI 精准分域、`H-038`/`H-041` 收口及 [testing-strategy.md](testing-strategy.md) 分层策略落地 | 跟进 `H-046` 合并后，按 [harness-backlog.md](../exec-plans/harness-backlog.md) 仅对重复出现 ≥ 2 次的系统性缺口补守卫 |
| 前端 | B | Vitest 54 文件 / 533 项用例定义（纯逻辑切 Node 池 + vmThreads 并行），`design-guard` 零未豁免报错，6 份 Playwright E2E（32 项用例定义，日常功能单模式 / 视觉双模式分流）；存量仍有跨层重复与锁 Tailwind 类名单测债（`D-004`） | 完成双平台实机冒烟，后续改到对应模块时按 [testing-strategy.md](testing-strategy.md) 渐进清理 `D-004` |
| Rust 后端 | A | 13 个 crate 与 `src-tauri`（共 14 个 workspace crate）具备 558 个测试定义，已完成 M1.5 全仓架构边界重组（脱敏/沙箱/命令守卫/公共传输全收口与生产体量棘轮 `G-04`/`G-05`）；存在 7 份 `layering.rs` 与重复测试夹具债（`D-005`） | 完成 Windows / macOS 真机钥匙串与桌面壳层手动冒烟，择机收口 `D-005` |

评分含义：A 测试完整、近期无缺陷；B 主要路径有测试；C 测试薄弱或近期有回归；D 没有测试或已知严重问题。
