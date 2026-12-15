---
status: doing
updated: 2026-12-15
task: T-169
---

# T-169　Rust 原生操作调度与故障恢复

风险 high。依据 [ADR-0035](../architecture/adr/0035-harness-operation-scheduling.md) 和 [迁移计划](../exec-plans/active/harness-v4-migration.md) 的 A、B 阶段及 H4-09、10。在独立 xtask 中交付可运行的操作图、Git 快照调研、GitHub 观测、SQLite 领取协议和隔离工作区。禁止自动替用户合并或确认验收。

## 验收

1. 固定回放 #307、#308。CI 运行时可启动候选调查；同一事件重放不能重复派发。依赖尚未合入、验收未决、非法图、缺失检查、上游变化时能说明阻塞原因。
2. 两个连接争用同一资源只能有一个写入者。演练失效、租约超时、重复完成与重启，旧代号不能释放新租约。真实工作区有改动时不得自动清理。
3. 真实 Git 快照与一轮 PR CI 对照，记录被调查的提交、命中位置、开始时间与重用依据。用不同内容和相同内容的 squash 测试失效边界。真实验收结论单独记录。
4. 默认单重算槽、每工作区单写者；对独立任务并发作业，强耦合只允许提前调研。无法确认远端状态时不开放相关写入。调度崩溃后仍可独立运行质量工具。

## 最小输入与事实

Plan 接收 TOML 或 Markdown 内唯一的 hx-plan 围栏。以下只回放，不据此重新开工历史任务。

```hx-plan
name = "resume"
[[op]]
id = "T-168.contract"
kind = "research"
pr = 308
trigger = "candidate"
paths = ["src/types/ipc-chat.generated.ts"]
symbols = ["step_retry_scheduled"]

[[op]]
id = "T-168.write"
kind = "implement"
after = ["T-168.contract"]
pr = 308
locks = ["ipc-codegen"]
```

同一图内 id 唯一，after 全满足才可领取。带 pr 的写入必须等 merged。人工关口使用独立 acceptance 操作并显式列入后继的 after。领取标识由计划、操作、输入指纹、尝试代号组成，归还时必须一致。外部通知仅唤醒，执行前从 GitHub 重读主线、候选 HEAD、检查与合并结果，再用 Git 核对提交和内容。离线回放只模拟调查瞬时完成，不产生实际许可。

回放输入是按观察时间排列的 JSON 数组，每项形如 `{"pr":308,"stage":"ci","head":"797058a2","content":"0e6997cf"}`。时间为 2026-12-15 UTC+8。下表使用提交和 Git blob 的唯一短前缀，线上比对完整对象。每次按顺序应得到 run、invalidate 或 reuse；合入前写入始终 blocked，最后才 ready。

| PR 与读取文件 | candidate 初版 → 修复版 | ci → green → merged | 调研预期 |
|---|---|---|---|
| #307，`crates/agent-core/src/run_control.rs`，符号 `RunControl` | 18:28:29 d4849e39 / 30a73064 → 18:41:54 707bc447 / b8bf3a28 | 18:43:26 → 18:49:37 → 18:50:10 2d3b657d | run → invalidate → reuse → reuse → reuse |
| #308，上例 | 19:28:59 ca7bf9d5 / 0e6997cf → 19:46:55 797058a2 / 0e6997cf | 19:48:54 → 19:55:00 → 19:55:43 c9bb6ae7 | run 后均 reuse |

ci 和 green 延用修复版输入，merged 使用实际主线提交及合入后的文件内容。把 trigger 改成 ci 时，首次调查应在 CI 启动时发生。新增乱序回调只能触发重读，不能覆盖更新的事实。
