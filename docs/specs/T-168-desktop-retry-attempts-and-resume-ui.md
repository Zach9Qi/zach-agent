---
status: todo
updated: 2026-12-15
task: T-168
---

# T-168：桌面端重试等待、Attempt 折叠时间轴与恢复交互 UI

依据 [ADR-0034](../architecture/adr/0034-resilience-resumable-turns-and-run-control.md) 第 3–5 节与 [exec-plan](../exec-plans/active/resilience-and-run-control.md) Phase 1。依赖 [T-167](T-167-runtime-run-control-resume-session-and-ipc.md) 合并。

## 目标

1. 在步骤时间轴内展示重试等待态（原因、尝试次数、倒计时）与「立即重试」「停止」即时控制。
2. 中途断流自动重试时清空主正文未定稿残字，并将失败 `Attempt` 折叠收入步骤时间轴详情。
3. 为异常失败、用户取消、步数上限与进程重启未竟（`session.resumable`）提供统一的「重试 / 继续」入口（瞬态/限流类附可切换模型提示；鉴权/欠费类仅提供「前往设置」）。

## 非目标

- 不更改后端重试逻辑、IPC 契约或顶层窗口/主列表滚动壳层。
- 不实现运行中 `Steer` / `Follow-up` 排队交互与输入舱队列条（留待 Phase 2）。

## 详细设计

### 1. 前端服务层接入、重试等待态与中途断流草稿清理
- `src/services/chat.ts`、`src/test/frontend-hygiene.test.ts` 与 `src/test/tauri-mock/{router,sessions,session-stream,types}.ts`：新增 `resumeSession` 与 `skipRetryWait` Tauri IPC 封装（与 UI 真实消费同 PR 上线，零死导出），同步 `EXPECTED_TAURI_COMMANDS` 与测试 mock。
- `src/features/chat/timeline/step-reducer.ts` 与 `step-projection.ts`：
  - 消费 `step_attempt_failed`、`step_retry_scheduled` 与 `step_retry_resolved`：记录失败 `Attempt` 明细到当前步，并在 `resetDraft === true` 时同步清空主正文/思考未定稿残字，防止半截文本残留到下次输出。
  - 在步投影模型上维护等待元数据（失败原因、当前尝试/最大尝试、目标唤醒时间戳、可恢复类别），收到 `step_retry_resolved` 后收敛等待态。
- `src/features/chat/timeline/StepTimeline.tsx`、`StepGroup.tsx`、`StepTimelineRows.tsx`：
  - 等待态在对应步骤行内展示失败原因、尝试序号、每秒刷新倒计时及「立即重试」（触发 `skipRetryWait`）和「停止」（触发 `cancelRun`）按钮。
  - 失败 `Attempt` 记录（含实时事件、历史回放 `TraceStepDto.attempts` 以及跨 `run_id` 保留的历史失败步）默认折叠在步骤时间轴明细内，展开后显示模型名、耗时/首字耗时与脱敏错误信息。

### 2. 终态与重启恢复交互
- `src/features/chat/state/use-chat-stream-runner.ts`、`use-chat-sessions.ts`、`ChatWorkspace.tsx` 与 `message/ChatMessageList.tsx`：
  - 覆盖 4 类恢复入口：流式失败、用户取消、达到 `max_steps` 以及重开会话时 `session.resumable === true`。
  - 根据 `IpcError.category` 区分动作：当分类为 `auth` 或 `billing` 时只显示「前往设置」按钮（引导打开设置页）；其余中断场景显示「重试 / 继续」按钮（调用 `resumeSession`，不追加用户气泡），并在瞬态或限流/超 60s 快速失败提示旁附带“可切换模型后继续”的引导文案（配合现有模型选择器先行切换）。

### 3. 视觉与交互约束
- 严格使用 [docs/design/tokens.md](../design/tokens.md) 语义 token（如 `bg-surface-raised`、`bg-surface-subtle`、`bg-danger-soft`、`text-danger`、`text-warning`、`text-fg`、`text-fg-secondary`、`border-hairline`）与现有 `Button` 组件原语，不在源码中硬编码十六进制色值或独立字号体系。
- 遵守 [docs/design/anti-patterns.md](../design/anti-patterns.md)：重试等待条与折叠 `Attempt` 保持低侵入平铺层次，不堆叠厚重阴影卡片或高亮弹窗；不改顶层窗口布局与滚动物理。

## 验收标准（含单一归属层验证）

- [ ] 前端行为测试验证（`src/features/chat/` 与 `src/test/tauri-mock/`）：
  - 中途断流收到 `step_retry_scheduled { resetDraft: true }` 后清空未定稿残字并将失败尝试收入步骤折叠明细；收到 `step_retry_resolved` 后退出等待态。
  - 点击「立即重试」调用 `skip_retry_wait`，点击「停止」调用 `cancel_run`；在失败（非 `auth`/`billing`）、取消、`max_steps` 与 `session.resumable === true` 四种状态点击「重试 / 继续」均调用 `resume_session` 且不产生重复用户消息。
  - `category` 为 `auth` 或 `billing` 时仅呈现「前往设置」动作而不渲染「重试 / 继续」。
  - check: `bun run test`
- [ ] 类型、样式守卫（`eslint` 含 `design/design-guard` 与 `design/control-rhythm`）及全仓门禁通过；并经主会话内置浏览器实机核对亮/暗双模式与 [docs/design/anti-patterns.md](../design/anti-patterns.md) 第 2 节（等待态、折叠 `Attempt` 与恢复栏的对比度、留白与信息层级，未改顶层布局/滚动壳层，不另增 `e2e/*.spec.ts` 用例）。
  - check: `bun run typecheck; if ($LASTEXITCODE -eq 0) { bun run lint }; if ($LASTEXITCODE -eq 0) { python harness/bin/hx.py gate }`

## 待澄清

无（8 项架构与交互决策已全部确认）。
