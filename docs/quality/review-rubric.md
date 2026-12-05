---
status: active
updated: 2026-12-05
---

# 审查标准

reviewer 子代理和人类抽查都用这份标准。reviewer 的输出结构见 harness/templates/review-schema.json；审查按风险分级进行，见 [操作手册](../runbooks/README.md)。

## 分工原则
- 能用代码检查出来的错误必须在审查前暴露：编译、类型、格式、lint、slop、测试完整性、分层结构、单测与 clippy 都由 pre-commit、pre-push、CI 负责。门禁没全绿就不进入审查。
- 审查只做静态阅读：对照 spec 判断语义、推演测试约束力、构造失败场景、审视安全设计。reviewer 不构建、不跑测试、不写探针脚本。
- 只有运行才能确认的疑点，说明缺测试，按 major 报并给出该补的测试。
- 审查里发现的、本可被机器拦住的问题记在 finding 的 `gate_gap`。修复时同一个 PR 里补上对应检查（harness 层面的检查较大时登记到 harness-backlog），在 PR 描述逐条勾对；进入复审时核验检查已补。

## 审查顺序
1. **先看测试改动**。代理最常见的作弊方式是改断言去迁就错误的实现。测试被放宽却没有 spec 依据，直接 blocker。
2. **再看验收项**。逐条判断 met / unmet / unverifiable，证据写测试名和 `文件:行号`；只能靠运行确认的标 unverifiable 并写缺什么测试。
3. **最后看实现**。按 reviewer.md 的必查清单逐项过。

## 严重度
| 级别 | 定义 | 例子 |
|---|---|---|
| blocker | 错误结果、数据丢失、安全问题、验收项不满足 | 未校验的路径传给文件 API；断言被删 |
| major | 特定条件下出错，或关键行为没有测试约束 | 超时分支吞掉错误；只测了 happy path |
| minor | 确实的小缺陷，不是风格 | 错误提示文案与 spec 不一致 |

有 blocker 或 major 就必须 request_changes。是否进入复审按 [操作手册](../runbooks/README.md) 风险分级执行：`high` 与放宽类 `harness` 有任何 blocker/major 均须复审（最多 3 轮）；`medium` 与非放宽 `harness` 仅存在 `blocker` 时复审（最多 3 轮，第 3 轮仍有 `blocker` 交人类），首轮或复审后已 0 `blocker` 仅余 `major` 时停止复审，由作者修复并在 PR 描述逐条附“finding → 修复提交 → 约束测试名”后合并。

## 什么不算问题
- 编译、类型、格式、lint、测试是否通过：门禁管。
- 风格、命名偏好：不报。
- “可以抽象得更好”：没有具体的复用场景就不报。
- 没有失败场景的担忧：写不出“什么输入/状态 → 什么错误结果”，就不报。
- 首个正式版本发布前的向后兼容缺失：旧库无迁移、旧 IPC 字段被删、无废弃别名都不算缺陷（AGENTS.md“发布前不做兼容”）；反过来，为兼容而新增的迁移或兜底代码属于范围蔓延。

## 测试质量的判据
- 把实现里的一个条件取反，至少有一个测试会失败（审查时静态推演，指出测试名）。
- 断言检查的是行为结果，而不是“函数被调用了”或 `toBeDefined`。
- 错误路径至少一个测试。
- 不依赖执行顺序、不依赖真实网络和时间（用替身和假时钟）。

## 人类抽查
人类每周随机抽查已合并的 `low` 或免复审 `medium` PR，按本文件独立核对，并跟踪合并后修复 PR 的数量。如果发现 reviewer 漏掉 blocker/major 或 major 修复不到位，把漏掉的模式补进 reviewer.md 或 lint（通过 harness-backlog），必要时回退 `medium` 免复审策略。
