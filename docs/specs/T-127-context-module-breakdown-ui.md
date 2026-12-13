---
status: doing
updated: 2026-12-13
task: T-127
---

# T-127 上下文六模块估算分布浮层 UI 与运行态精确上下文保持

## 目标
让用户点击底部会话指标带的「上下文」微项时，在保留顶部模型精确总占用与窗口水位的基础上，能直观查看六个业务模块（系统指令、工具定义、压缩摘要、对话文本、工具调用与输出、图片附件）的估算分布（自动隐藏 0 值模块），并在同一模型/工作区下发起新消息或跨步执行期间保持已有的精确上下文展示不闪烁消失。

## 范围
- 做：
  - `src/features/chat/compaction/compaction-helpers.ts`：
    - 新增纯函数 `buildContextBreakdownItems(status: ContextStatusDto): ContextBreakdownItem[]`，按固定业务顺序映射 `status.breakdown` 六项（`系统指令` / `工具定义` / `压缩摘要` / `对话文本` / `工具调用与输出` / `图片附件`），过滤 `<= 0` 或非有限数值项（0 值隐藏），并以非零项总和（生产环境严格等于 `usedTokens`）计算各模块估算占比 `sharePercent`（`0..=100` 两位小数）与 `shareLabel`（单项为 `100%`，多项时非零不足 `0.5%` 显示 `<1%`、未达 `100%` 舍入封顶 `99%`）。
  - `src/features/chat/compaction/ContextStatusPopover.tsx`：
    - 保留顶部权威精确总量展示：已知窗口（`windowTokensKnown && windowTokens > 0`）展示 `used / window`、总百分比、单段压力色进度条、自动压缩阈值刻度线与数值行；未知窗口展示精确已用 token 数与未对齐窗口说明，仍不展示 `/ 200k`、窗口百分比、总窗口进度条及兜底阈值。
    - 在顶部精确区与降级提示/底部 `/compact` 提示之间新增只读「模块构成 / 估算占比」分区（已知与未知窗口共享，仅当存在非零模块时渲染）：逐项渲染模块名称、估算 token 数（千分位）、占当前已用上下文百分比及单色中性比例条（全量复用 `docs/design/tokens.md` 语义类，零彩虹色与零 `design-waiver`）。
    - 同步调高 `MAX_POPOVER_HEIGHT` 至 `440`（小视口仍由 `computeAvailablePopoverHeightAbove` 自动钳位滚动），避免常规窗口下 6 项齐显时出现窄滚动条；保持无头部来源徽章与无弹窗手动压缩表单。
  - `src/features/chat/state/session-helpers.ts`：
    - 收敛 `updateContextStatusInTranscript`：流中收到 `exact_plus_delta` 且未触发硬裁剪（`!status.appliedHardTruncate`）时，若会话已持有可用 `exact` 快照，则保留该快照直到更新的 `exact` 到来、压缩发生或轮末 `getSessionDetail` 刷新；收到新 `exact`、`estimated`（模型/工作区/协议锚点失效）或硬裁剪时立即覆盖。
    - 收敛 `recordStreamCompactedInTranscript`：流中压缩检查点提交后立即清空旧 `contextStatus`（置 `null`），避免展示压缩前的过期高水位。
  - 更新 `docs/design/patterns.md`、纯函数单测、组件单测与顶层流事件集成测试。
- 不做：
  - 不修改任何 Rust 后端代码、IPC 契约或 `AgentEvent::ContextStatusUpdated` 事件序列（单轮步末补发 `exact` 遥测归后续独立后端 PR，遵守“涉后端/IPC 与纯 UI 拆 PR”）。
  - 不恢复 Popover 头部来源徽章或弹窗内手动压缩表单，不改动 `/compact` 命令流与 `CompactionDivider`。
  - 不新增任何自定义色彩 Token 或 `design-waiver`。

## 行为规格
1. **给定** `ContextStatusDto` 为已知窗口精确态（`usageSource === "exact"`、`windowTokensKnown === true`），其中部分模块非零（如 `systemTokens`、`toolsTokens`、`conversationTokens`、`toolIoTokens`）而其余模块为 `0`（如 `summaryTokens === 0`、`mediaTokens === 0`）；
   **当** 打开「上下文占用」只读浮层；
   **那么** 顶部继续展示精确总量、单段窗口进度条与自动压缩阈值；下方「模块构成 / 估算占比」分区按固定顺序仅渲染 4 个非零模块的估算 token 数、占当前已用上下文的百分比与比例条，严格隐藏 `压缩摘要` 与 `图片附件` 两项 0 值模块；仍无头部「精确/估算」来源徽章与弹窗手动压缩表单。
2. **给定** `ContextStatusDto` 为未知窗口精确态（`usageSource === "exact"`、`windowTokensKnown === false`）且存在非零模块；
   **当** 打开「上下文占用」只读浮层；
   **那么** 触发按钮与顶部区域仍仅展示精确已用 token 数与未对齐窗口说明，不出现 `/ 200,000`、窗口占用百分比、窗口总进度条或兜底自动压缩阈值；下方「模块构成 / 估算占比」正常展示非零模块的估算 token 数与占当前已用的比例（不依赖兜底 200k 窗口）。
3. **给定** `ContextStatusDto.breakdown` 六项全部为 `0`（或极端单模块/极小占比组合）；
   **当** 调用 `buildContextBreakdownItems` 并渲染浮层；
   **那么** 全零时返回空数组且不渲染「模块构成」分区；单模块非零时占比为 `100%`；多模块非零且某项不足 `0.5%` 时该项显示 `<1%`、大项封顶 `99%`。
4. **给定** 已有会话当前持有可用 `exact` 上下文快照；
   **当** 流中依次收到 `exact_plus_delta`（未硬裁剪）、更新的 `exact`、`context_compacted`、以及 `estimated` 或 `appliedHardTruncate: true`；
   **那么** `exact_plus_delta` 保持原 `exact` 快照不隐藏指标带入口；更新的 `exact` 立即刷新展示；`context_compacted` 立即清空过期 `exact` 快照使入口隐藏；`estimated` 与硬裁剪立即覆盖并隐藏入口；空闲态 `getSessionDetail` 刷新始终以权威返回覆盖。

## 验收项
| id | 描述 | 检查命令 |
|---|---|---|
| A1 | `compaction-helpers` 与 `session-helpers` 纯函数单测覆盖六模块顺序、0 值隐藏、占比格式化（`100%` / `99%` / `<1%`）与流中精确态保持/失效边界 | `bun run test -- src/features/chat/compaction-helpers.test.ts src/features/chat/state/session-helpers.test.ts` |
| A2 | 组件与顶层接线测试覆盖已知/未知窗口六模块浮层展示、0 值隐藏、无来源徽章/压缩表单，以及流中 `exact_plus_delta` 保持、新 `exact` 刷新与 `context_compacted` / `estimated` 清空 | `bun run test -- src/features/chat/ChatWorkspace.compaction.test.tsx src/app/App.compaction.test.tsx` |
| A3 | 样式全部使用 `docs/design/tokens.md` 语义类，`design-guard` 零未豁免报错，亮/暗双模式核对 `docs/design/anti-patterns.md` 第 2 节无色彩过载与暗色走样；完整门禁全绿 | `python harness/bin/hx.py gate` |

## 设计要点
- **顶部精确 + 下方估算的分层语义**：延续 [T-120](T-120-context-ui-exact-only.md) 与 [T-126](T-126-context-module-breakdown-contract.md)，顶部维持模型真实回报的总量与单一压力色窗口进度条；下方用发丝线分隔出「模块构成 / 估算占比」分区，明确标注估算属性并复用中性 `bg-fg-secondary` / `bg-control-track` 微比例条，避免 6 色彩虹条违背 `docs/design/anti-patterns.md`。
- **与后续后端步末补发解耦的流态保活规则**：依据 [T-119](T-119-exact-context-telemetry.md) 契约，`exact_plus_delta`（无硬裁剪）严格代表同模型、同配置指纹、同压缩检查点下仅存在未送模增量消息，而 `estimated` 与 `context_compacted` 代表锚点失效；因此前端在 `updateContextStatusInTranscript` 中仅对非硬裁剪 `exact_plus_delta` 保留既有 `exact`，既消除跨轮/跨步闪烁，又不掩盖切模型/切工作区/压缩/硬裁剪后的失效，且天然兼容后续后端步末补发 `exact` 的实时跳动更新。

## 待澄清
- 无（模块清单、0 值隐藏、等比归一化、未知窗口边界与流态保持策略均已确认）。
