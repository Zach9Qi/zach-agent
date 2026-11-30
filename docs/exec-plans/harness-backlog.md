---
status: active
updated: 2026-11-30
---

# harness 改进清单

代理对 harness（门禁、钩子、模板、子代理 prompt）的改进建议写在这里。harness 受保护，由人类开启 harness 模式（`HX_UNLOCK_HARNESS=1`）后实施，或由人类在 PR 上加 `harness-approved` 标签。

每条写清：现象（附 events.log 或进度日志里的证据）、出现次数、建议的机械化方案。同一问题出现两次以上才值得改 harness。

已修复条目归档于 [completed/harness-changelog.md](completed/harness-changelog.md)（下一可用编号：`H-011`）。

| 编号 | 现象 | 证据 | 建议 | 状态 |
|---|---|---|---|---|
| H-008 | 跨模型审查没有轮次和耗时记录，一次审查 17 分钟，事后只能翻 agy 的会话库才知道时间花在哪 | T-001 第二次审查 1003 秒：44 次模型调用，约 60 次工具调用，单轮模型响应 5–20 秒、最长 71 秒；工具本身多在 1 秒内，最慢的是 `bun run build`（17 秒）和 `cargo test`（约 9 秒）。查 tauri 2.13.0 源码约 2.5 分钟（查出 major：双击拖动区域缺权限），查 tauri-utils 配置约 2 分钟（只得出一个 minor） | 先记录不限制：`hx review run` 把 `duration_seconds`、`num_turns`、`usage` 写进审查记录和 events.log；等数据攒够再决定要不要在审查指令里给优先级和预算。直接限制轮次可能漏掉像这次一样要读依赖源码才能发现的缺陷 | 观察 |
