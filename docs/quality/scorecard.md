---
status: active
updated: 2026-12-06
---

# 质量评分

每个里程碑结束时更新一次。评分要有依据（测试覆盖、近期缺陷、审查意见），给不出依据的写“未评估”。

| 模块 | 评分 A–D | 依据 | 下一步 |
|---|---|---|---|
| harness | B | 83 项自测覆盖守卫、钩子 I/O、检查规则、门禁分派与过期交接过滤，PR #71–#82 双平台 CI 24/24 首过；命令守卫仍为启发式正则（H-038），侧栏子树组合检查待补（H-036） | M1 结束统一收口 [harness-backlog.md](../exec-plans/harness-backlog.md) H-036～H-039 |
| 前端 | B | Vitest 34 文件 / 767 项全绿，`design-guard` 零报错零豁免，Playwright 亮/暗 E2E 覆盖时间轴/审批/设置/滚动路径；近期 T-040 曾因 `Collapse` 缺 `relative` 漏出 255px 空白（T-042 已修并补 `e2e/layout-invariants.ts`），交互 hook 关键分支缺自动变异检测（H-039） | M1 结束评估 `src/lib/ui/` 定向变异测试，并完成双平台实机冒烟 |
| Rust 后端 | A | 9 个 crate 与 `src-tauri`（共 10 个 workspace crate）具备 466 个单测/集成测试定义（三协议往返、SQLite v4、沙箱/终端边界、行级脱敏性质测试、双端 IPC 黄金契约与分层结构测试），PR #71–#82 零合并后缺陷 | 完成 Windows / macOS 真机钥匙串与桌面壳层手动冒烟 |

评分含义：A 测试完整、近期无缺陷；B 主要路径有测试；C 测试薄弱或近期有回归；D 没有测试或已知严重问题。
