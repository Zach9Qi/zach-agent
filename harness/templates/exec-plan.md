---
status: active
updated: YYYY-MM-DD
---

# 执行计划：名称

## 目标与完成标准

## 任务拆分与并发编排
| 任务 | 依赖 | 风险 | 写集（write_scope） | 并发档位 | 预取时机（prefetch） |
|---|---|---|---|---|---|

并发档位说明（操作级流水线，见 `docs/runbooks/README.md`）：
- `prefetch`（全任务默认）：只要 Spec 冻结，上游进入 `gate`/`review`/`ci` 等待态即并发派 `explorer` 调研，由主控将摘要写入 `<git-common-dir>/hx-prefetch/<T-xxx>.md`。
- `parallel-impl`：写集无交集或仅依赖已冻结契约，直接多 worktree 并发 `impl`（重型 `hx gate` 自动排跨进程锁）。
- `serial-impl`：强代码/Schema/SPI 耦合，仅并发预取调研，`impl` 严格等上游合并 `main` 后再从干净 `main` 拉起。

## 决策日志
- YYYY-MM-DD：决定……，因为……

## 进展
完成后移到 docs/exec-plans/completed/，并把 status 改成 done。
