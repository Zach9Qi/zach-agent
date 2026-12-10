---
status: active
updated: 2026-12-10
---

# harness 改进清单

代理对 harness（钩子守卫、机械检查、git 钩子、CI、模板、子代理 prompt）的改进建议写在这里。里程碑中途只修阻塞性 bug，其余改进记入本表，里程碑结束时统一处理并单独开 PR。

每条写清：现象（附 PR、CI 运行或命令输出里的证据）、建议的机械化方案，以及**替换/删除什么**（写不出来默认只记录不实施）。同一问题出现两次以上才值得改 harness。

已修复条目归档于 [completed/harness-changelog.md](completed/harness-changelog.md)（下一可用编号：`H-050`）。

| 编号 | 现象 | 证据 | 建议 | 替换/删除 | 状态 |
|---|---|---|---|---|---|
| H-039 | 前端交互 hook 的关键分支删掉一行后所有用例仍通过，门禁无从发现（`use-stick-to-bottom.ts` 的 `lastTop = top` 与暂停期防误闪 `return;`；T-050 拆分后的 `src/app/hooks/` 跨 hook 桥接与异步失败分支） | 2026-12-06 T-042 审查 R1 `gate_gap`（作者对 5 处关键行手工删行复核均失败）；2026-12-06 T-043 审查 R1 `gate_gap`（新用例漏调 `clampScrollTop` 致 `handleResize` 暂停期 `return;` 变异逃逸，同类第 2 次出现）；2026-12-07 T-050 审查 R1 `gate_gap`（`src/app/hooks/` 跨 hook 桥接与异步失败分支变异逃逸） | 2026-12-06 已先落地三项低成本防线：`use-stick-to-bottom.test.tsx` 默认启用持久化 `clampScrollTop`、`reviewer.md` 必查清单单列 `src/lib/ui/` 交互 hook 删行推演、`e2e/layout-invariants.ts` 公共几何不变量断言；余留项：M1 收尾评估对 `src/lib/ui/` 与 `src/app/hooks/` 接入定向变异测试（如 Stryker） | 里程碑结束评估是否补定向变异测试 | todo |
| H-047 | 新增 Rust 集成测试单函数超过 200 行（串行堆叠多场景的“多幕剧”）时，`hx check tests` 不会提醒按场景拆分为聚焦小测试 | 2026-12-09 T-068 审查 R1 两条 minor `gate_gap`（`providers_and_policy.rs:5676` 364 行、`approval_workspace.rs:1828` 340 行） | 里程碑收尾评估在 `harness/bin/lib/checks.py` 的 `tests` 检查中对新增超 200 行测试函数发出软提醒（与 `testing-strategy.md` 第四节对齐） | 无（首次出现，先只记录） | todo |
