---
status: active
updated: 2026-12-05
---

# harness 改进清单

代理对 harness（钩子守卫、机械检查、git 钩子、CI、模板、子代理 prompt）的改进建议写在这里。实施时单独开 PR，在描述里写清理由。

每条写清：现象（附 PR、CI 运行或命令输出里的证据）、出现次数、建议的机械化方案。同一问题出现两次以上才值得改 harness。

已修复条目归档于 [completed/harness-changelog.md](completed/harness-changelog.md)（下一可用编号：`H-038`）。

| 编号 | 现象 | 证据 | 建议 | 状态 |
|---|---|---|---|---|
| H-036 | `harness/eslint/design-guard.js` 按独立 token 校验，无法阻止在 `bg-surface-sidebar` 子树内误用 `bg-danger-soft`（T-018 审查遗留 `gate_gap`） | 2026-12-02 PR #37 / T-018 审查 `efcd505e` R1 `gate_gap`；现 `design-guard.js` 尚未覆盖该组合 | 在 `design-guard.js` 或前端设计结构测试中补充侧栏子树内 `bg-danger-soft` 组合禁用检查并配正反用例 | todo |
| H-037 | `test-waivers.json` 按文件整体豁免，理由里没逐条列出被删的测试函数，审查时难以核对每个被删用例是否真对应已删除的行为 | 2026-12-05 harness 轻量化 PR 1 审查 R1 `gate_gap`：被删的两条“删除文件 + 过期交接”用例约束的行为仍在，豁免理由未覆盖，靠审查发现 | 豁免理由要求列出被删测试函数名，或由 reviewer 必查清单覆盖；按轻量化方案“新增必须替换”原则，在里程碑结束时与其他检查一起评估 | todo |
