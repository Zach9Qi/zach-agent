---
status: done
updated: 2026-12-14
task: T-154
---

# T-154：输入舱轻量预设胶囊与上下文 Popover 生效提示词/诊断只读检视（P1 垂直切片收官）

## 目标

在主对话输入舱底部工具行落地轻量预设切换胶囊，并在既有上下文指标带 `shadow-popover` 内挂载「查看生效提示词与诊断」只读检视入口，完成 ADR-0032 **P1 最小可运行垂直切片**供人类端到端实测（契约见 [ADR-0032](../architecture/adr/0032-prompt-and-skill-system.md) 第 5 节与 [patterns.md](../design/patterns.md) 第 6 节）。

## 范围

- **做**：
  - `src/features/chat/composer/`：新增 `PresetSwitcher.tsx`，嵌入 `ChatComposer.tsx` 底部工具行（与模型胶囊、工作区胶囊、权限模式胶囊同排，窄栏自适应截断）；默认按 `listPresets()` 返回的 `defaultPresetId`（为空时「通用」`null`）初始化，浮层列出「通用」、内置「代码助手」与用户自定义预设；**提前将可选回调 `onOpenPromptSettings?: () => void` 从 `ChatWorkspaceProps` → `ChatComposerProps` → `PresetSwitcher` 透传就绪**（本任务中未传入 `onOpenPromptSettings` 时隐藏设置跳转图标，无死按钮，使 Wave 8 的 `T-161` 仅需在 `App.tsx` 传入回调而无需碰 `ChatWorkspace.tsx`/`ChatComposer.tsx`，彻底消除与 `T-160` 的并行冲突）。
  - `src/features/chat/`：在 `ChatWorkspace.tsx` 与会话发送/新建状态中接入 `SessionSummaryDto.presetId` 与 `ListPresetsResultDto`（空草稿切换预设更新本地草稿并按 `PresetSummaryDto` 可选建议字段回显权限模式/模型，不静默覆写用户显式选择；已有闲置会话切换预设调用 `setSessionPreset` 并用返回的 `SessionSummaryDto` 同步会话列表；运行中禁用切换）。
  - `src/features/chat/compaction/ContextStatusPopover.tsx`（及配套只读 `EffectivePromptDialog.tsx`）：在现有 `shadow-popover` 底部操作区新增轻量「查看生效提示词与诊断」入口，点开标准 `Dialog` 按需调用 `getEffectivePromptPreview` 展示三段实际送模内容、来源文件清单、按层估算 token 分布及预算截断/缺失预设警告，不新增画布独立按钮。
  - `harness/arch-baseline.json`：清零 `T-153` 暂记的 `src/services/prompts.ts` 3 项死导出。
- **不做**：
  - 不实现设置页第 5 分类「指令与技能」（归 `T-161`/`T-162`）与 `/` 三分组菜单（归 `T-160`）；不新增 E2E 文件（走组件单测 + `design-guard` + 主会话内置浏览器双模式验收）。

## 行为规格

1. **预设胶囊行为**：新会话默认按 `defaultPresetId` 或「通用」（`null`）初始化；点开 `shadow-popover` 浮层可切换至「代码助手」或任意已发现预设；发消息时随 `send_message` 传出 `presetId`；在已有闲置会话切换时立即调 `setSessionPreset` 并刷新会话状态，失败时回滚并内联提示；会话流式运行中胶囊置禁用态防与冻结快照冲突。
2. **生效提示词与诊断检视**：在上下文指标带打开 `ContextStatusPopover`，点击「查看生效提示词与诊断」弹出只读 `Dialog`，依次呈现 L0 静态段 / L1+L2 会话段 / L3 动态尾段的来源文件与估算 token、三段只读正文折叠/切换视图，以及所有截断/解析失败/缺失预设诊断条目；无诊断告警时不展示多余空警告框。
3. **静谧精密视觉规范**：输入舱工具行保持低密度克制布局，不增加彩色药丸与装饰徽章；仅用 [tokens.md](../design/tokens.md) 语义类与 `~icons/lucide/*` 中性线性图标（禁 `sparkles`/`wand` 等 AI 俗套图标），`design-guard` 零违规。
4. **P1 人类实测验收门**：本 PR 合并后暂停推进 Wave 5（`T-155`），由人类在真实桌面端实测通用态 vs「代码助手」、外部目录首次一次性信任弹窗、`profile.md`/`AGENTS.md` 注入、上下文预览诊断与前缀缓存命中，确认体验无偏差后再开启 P2/P3。

## 验收项

| 编号 | 行为与结果 | 归属层 | 验证命令 |
|---|---|---|---|
| A1 | `PresetSwitcher` 草稿与已有会话切换、运行中锁定、以及 `ContextStatusPopover` 触发只读生效提示词/诊断弹窗与错误态测试通过 | 前端组件单测 | `bun run test -- src/features/chat/composer src/features/chat/compaction` |
| A2 | `dead_exports` 清零、`design-guard` 零违规与全量门禁全绿；基于主会话内置浏览器核对亮/暗双模式符合 [anti-patterns.md](../design/anti-patterns.md) 第 2 节 | 静态守卫 + 双模式视觉核查 | `bun run lint; bun run test -- src/test/frontend-hygiene.test.ts; python harness/bin/hx.py gate` |

## 设计要点

- **按需拉取预览**：`getEffectivePromptPreview` 仅在用户点击「查看生效提示词与诊断」打开只读弹窗时调用，不在每次流式事件或每次悬停时轮询，零常驻性能开销。
- **无占位按钮且为 Wave 8 并行预铺线**：`ChatWorkspaceProps -> ChatComposerProps -> PresetSwitcher` 预先透传可选 `onOpenPromptSettings?: () => void`；未传入时不渲染设置图标按钮避免空壳入口，待 `T-161` 仅在 `App.tsx` 传入 `() => openSettings("prompts")` 即可点亮直达，与 `T-160` 零文件交集。

## 待澄清

- 后端 Follow-up IPC：前端已区分「未修改新会话（省略 `presetId`）」与「显式切回通用（传 `presetId: null`）」，因当前后端 `SendMessageInput.preset_id`（`crates/runtime-dto/src/session.rs` 的 `Option<String>`）反序列化无法区分未传与显式 `null`（本纯 UI 工作区禁改 `crates/`），需独立小范围 IPC PR 补齐（含 `crates/agent-runtime/tests/prompt_wiring.rs` 用例）以在全局 `defaultPresetId` 非空时支持新建会话首轮显式切回通用。
