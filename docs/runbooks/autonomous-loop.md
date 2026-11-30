---
status: active
updated: 2026-11-30
---

# 无人值守循环

`hx loop` 不看代理说了什么，只看机械状态：tasks.json 的状态、验证回执、审查记录。

## 每一轮做什么
1. 取下一个任务（`hx task next`：先续做 in_progress，再做 review，再按优先级取依赖已满足的 todo）。
2. 渲染 harness/templates/loop-prompt.md，用实现者 CLI 以 headless 模式运行（`claude -p` 或 `agy -p`）。
3. 代理结束后检查任务状态：
   - 变成 review：用另一个 CLI 运行审查，结果经 `hx review record` 校验。
   - approve：`hx task done` 重新执行验收命令（已被当前 HEAD 的 full 回执逐字覆盖的门禁命令除外），通过后推分支、开 PR；低风险任务开启 auto-merge，由 CI 必需检查放行。
   - request_changes：回到 in_progress，下一轮实现时 prompt 会指向审查意见。
   - 没变：尝试次数加 1。
4. 尝试次数达到 3 次就熔断为 blocked，写入人类收件箱。

## 运行
```
python harness/bin/hx.py loop --cli claude --reviewer agy --dry-run   # 先看看会做什么
python harness/bin/hx.py loop --cli claude --reviewer agy             # 真正运行
```
上限在 policy.json 的 `loop`：最多 8 轮、360 分钟，单次实现 60 分钟超时。CLI 参数也在那里，CLI 升级后改参数不需要改代码。

## 出问题看哪里
| 现象 | 看什么 |
|---|---|
| 某一轮没有提交 | harness/state/loop/T-xxx-impl-*.log（CLI 的完整输出） |
| 审查被拒收 | harness/state/reviews/T-xxx-*.json 的 validation_errors |
| 钩子拦了什么 | harness/state/events.log 里的 deny、stop_blocked |
| 需要人类做什么 | harness/state/inbox.md |

## 停止
Ctrl+C 即可。状态都在磁盘上，下次 `hx loop` 或交互式会话会从当前任务接着做。
