---
status: active
updated: 2026-11-30
---

# 审查标准

reviewer 子代理和人类抽查都用这份标准。reviewer 的输出结构见 harness/templates/review-schema.json；审查按需进行，见 [multi-agent](../runbooks/multi-agent.md)。

## 审查顺序
1. **先看测试改动**。代理最常见的作弊方式是改断言去迁就错误的实现。测试被放宽却没有 spec 依据，直接 blocker。
2. **再看验收项**。逐条判断 met / unmet / unverifiable，证据写测试名、命令输出或 `文件:行号`。
3. **最后看实现**。按 reviewer.md 的必查清单逐项过。

## 严重度
| 级别 | 定义 | 例子 |
|---|---|---|
| blocker | 错误结果、数据丢失、安全问题、验收项不满足 | 未校验的路径传给文件 API；断言被删 |
| major | 特定条件下出错，或关键行为没有测试约束 | 超时分支吞掉错误；只测了 happy path |
| minor | 确实的小缺陷，不是风格 | 错误提示文案与 spec 不一致 |

有 blocker 或 major 就必须 request_changes。

## 什么不算问题
- 风格、命名、格式：lint 管。
- “可以抽象得更好”：没有具体的复用场景就不报。
- 没有失败场景的担忧：写不出“什么输入/状态 → 什么错误结果”，就不报。

## 测试质量的判据
- 把实现里的一个条件取反，至少有一个测试会失败。
- 断言检查的是行为结果，而不是“函数被调用了”或 `toBeDefined`。
- 错误路径至少一个测试。
- 不依赖执行顺序、不依赖真实网络和时间（用替身和假时钟）。

## 人类抽查
人类每周随机抽一个已合并的低风险 PR，按本文件独立审查。如果发现 reviewer 漏掉了 blocker/major，把漏掉的模式补进 reviewer.md 的必查清单或校准示例（通过 harness-backlog），并考虑把它做成 lint。
