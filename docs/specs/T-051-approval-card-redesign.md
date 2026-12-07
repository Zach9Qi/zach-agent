---
status: doing
updated: 2026-12-07
task: T-051
---

# T-051 流内审批卡视觉层级、去重挂起态与授权文案重设计

## 目标
让用户在流内审批挂起时一眼看清要授权的真实目标、变更内容与生效边界，消除冗余状态提示和后端策略黑话，同时拉开常规审批与高风险警告的视觉梯度。

## 范围
- 做：
  - **流内审批卡重设计（`src/features/chat/ApprovalCard.tsx`）**：
    - 统一工具标题动词（`file_list` 由 `请求列举目录` 改为 `请求列出目录`，与时间轴工具行一致）。
    - 拉开常规审批与高风险视觉分层：常规审批使用对应工具的中性线性图标（`FolderOpen`/`FileText`/`FilePen`/`Terminal`/`Wrench`，`text-fg-secondary`），去掉右上角“普通风险”琥珀标签；仅高风险（`riskLevel === "high"`）显示琥珀 `TriangleAlert`、琥珀 `高风险` 标签与 `bg-warning-soft` 详情底。
    - 清理后端回退黑话并格式化行内代码：常规审批遇到默认未命中回退文案（`工具 \`…\` 未命中任何放行规则，按默认策略需人工审批`）时隐藏说明行；其余原因与所有高风险原因完整展示，并将反引号片段安全渲染为行内 `<code>`，不裸露原始反引号。
    - 参数详情语义化且严禁截断：透传 `workspaceRoot`，`file_list` 的 `"."` 展示真实工作区目录路径（无工作区时显示 `工作区根目录 (.)`）；`file_read` 附带行范围；`file_write` 带非空 `content` 时在路径下方展示完整写入内容（限高可滚）；`file_edit` 带 `old_string`/`new_string` 时复用 `diffLines`/`DiffBlock` 展示变更预览（无法 diff 时完整展示原文/新文）；`terminal_exec` 完整展示 `cwd` 与命令。单行短目标紧凑呈现（`px-3 py-2`），多行/预览块使用 `px-3 py-2.5`。
    - 明确授权范围并重构底栏：将 `始终允许` 更名为 `本会话始终允许`（收敛态为 `已在本会话始终允许`），推至底部左侧与右侧 `拒绝`（默认焦点）+ `仅本次允许`（实心墨黑主动作）物理分离；高风险态仍隐藏左侧按钮。卡片内边距收紧为 `my-2 px-3.5 py-3`。
  - **时间轴审批挂起去重与锁定态外观（`src/features/chat/{StepTimeline,StepGroup,StepTimelineRows}.tsx`）**：
    - 仅顶部汇总条保留唯一 `等待审批` 阶段文案与呼吸点；步头首行右侧在审批挂起时保持静态冻结耗时（无 `startedAtMs` 时留空），不再重复写 `等待审批` 与额外呼吸点。
    - 工具行正下方已挂载未决审批卡时，行右侧不重复渲染 `等待审批` 与呼吸点（已运行 ≥ 100ms 时静默保留冻结秒表，刚启动拦截时留白）；仅在无挂卡兜底暂停时保留静态 `等待审批`。`terminal_exec` 在审批挂起期间不提前自动展开空的“执行中”详情块，获批恢复运行后再自动展开一次。
    - `ToolRow` 的 `afterDetail` 缩进改为 `px-2`，使审批卡左右边界与步内正文、工具行、兜底审批卡对齐。
    - 审批锁定展开期间，外层与所属步头按钮设 `aria-disabled="true"`、取消悬停高亮并隐藏折叠箭头（步头保留图标占位避免 `第 K 步` 横向抖动）。
  - **输入舱审批阻塞态联动（`src/features/chat/ChatWorkspace.tsx`）**：
    - 透传 `workspaceRoot` 至 `StepTimeline` 与兜底 `ApprovalCard`。
    - 当前会话存在未决审批卡时，输入框占位符切为 `请先处理上方审批请求`，停止按钮降级为 `variant="outline"`，将视野内唯一实心墨黑主动作权重留给审批卡 `仅本次允许`。
  - **视觉样板页与规范同步**：同步更新 `src/features/design-specimen/{ApprovalCard.tsx,Conversation.tsx}`、`docs/design/patterns.md`、`docs/architecture/adr/0019-live-model-progress-and-structured-step-metrics-ui.md` 及全部相关单测与 E2E。
- 不做：
  - 修改任何 Rust 后端代码、审批策略引擎、IPC 契约或 SQLite Schema。
  - 修改 `src/styles.css` 语义色板、新增 Token 或引入 `design-waiver`。

## 行为规格
- 给定常规 `file_list` 审批（`arguments: { path: "." }`、`reason: "工具 \`file_list\` 未命中任何放行规则，按默认策略需人工审批"`、`riskLevel: "medium"`）与 `workspaceRoot: "C:\\work\\zach-agent"`，当渲染审批卡时，那么标题为 `请求列出目录`、图标为中性 `FolderOpen`、不渲染 `普通风险` 标签与默认回退原因行、详情块展示 `C:\work\zach-agent`、底栏左侧为 `本会话始终允许`、右侧为 `拒绝`（默认焦点）与 `仅本次允许`（`bg-ink`），整卡无琥珀色。
- 给定常规审批携带自定义或特定原因（含反引号片段如 ``子命令 `rm` 需确认``），当渲染审批卡时，那么原因行展示并将反引号内容渲染为 `<code>` 元素而非裸露反引号字符。
- 给定高风险审批（`riskLevel: "high"`），当渲染审批卡时，那么顶栏显示琥珀 `TriangleAlert` 与 `高风险` 标签、完整保留原因（含行内代码格式化）、详情容器使用 `bg-warning-soft` 且不截断参数、不渲染 `本会话始终允许`、默认焦点落在 `拒绝`。
- 给定 `file_write`（含 `content`）或 `file_edit`（含 `old_string`/`new_string`）审批，当渲染审批卡时，那么详情区展示完整路径并在下方呈现完整写入内容或 diff 预览（可滚动不截断）。
- 给定运行中步骤在 0.7s（工具已跑 0.4s）挂起审批，当未决审批卡挂在工具行下方时，那么顶部汇总条显示 `等待审批` 与冻结 `0.7s`，步头右侧显示静态 `0.7s`（无呼吸点、无重复 `等待审批`），工具行右侧显示静态 `0.4s`（无呼吸点、无重复 `等待审批`；若刚启动 < 100ms 则留白），外层与步头折叠按钮带 `aria-disabled="true"` 且点击不收起；批准恢复后计时连续续跑且恢复折叠交互。
- 给定会话存在未决审批卡且处于流式态，那么输入舱占位符显示 `请先处理上方审批请求`，停止按钮使用 `outline` 变体而非 `bg-ink`；审批收敛后恢复默认占位符与 `bg-ink` 停止按钮。

## 验收项
| id | 描述 | 检查命令 |
|---|---|---|
| A1 | 单测与集成测试覆盖审批卡高低风险分层、默认黑话过滤与反引号渲染、`file_list`/`file_read`/`file_write`/`file_edit`/`terminal_exec` 详情呈现、底栏文案与焦点、时间轴挂起去重与锁定外观、输入舱联动及 `design-specimen` 同步 | `bun run test -- src/features/chat src/features/design-specimen src/app/App.test.tsx` |
| A2 | 亮/暗双模式截图核验：由 `e2e/approval-workspace.spec.ts` 与 `e2e/step-timeline.spec.ts` 产出亮/暗 PNG 并逐图核对 [anti-patterns.md](../design/anti-patterns.md) 第 2 节；样式只用 [tokens.md](../design/tokens.md) 语义类，`design-guard` 零未豁免报错、零 `design-waiver` | `bun run test:e2e -- e2e/approval-workspace.spec.ts e2e/step-timeline.spec.ts && bun run lint` |
| A3 | 全工作区门禁全绿 | `python harness/bin/hx.py gate` |

## 设计要点
- 属于纯前端展示与交互收口，不改动任何 Rust 审批硬防线、IPC 载荷或持久化结构，风险等级为 `medium`。
- 安全底线严格不变：默认焦点落在 `拒绝`、高风险隐藏 `本会话始终允许`、命令与路径零省略截断。
- 同步演进 [patterns.md](../design/patterns.md) 第 4–6 节与 [ADR-0019](../architecture/adr/0019-live-model-progress-and-structured-step-metrics-ui.md) 第 4 节。

## 待澄清
（无；人类已于 2026-12-07 确认方案。）
