---
status: done
updated: 2026-12-15
task: T-164
---

# T-164 生效提示词预览升级（双段不可变前缀 + 轮次动态上下文）与延长缓存保留设置 UI

## 目标
让用户在「生效提示词与诊断」对话框中清晰区分不可变系统前缀与随用户消息按变更追加的轮次运行时上下文，并在设置页按需开关「延长缓存保留（Anthropic 1h / OpenAI 12h）」。

## 范围
- 做：
  - 更新 `EffectivePromptDialog.tsx` 与 `prompt-preview-helpers.ts`：标题与分段列表反映「双段不可变系统前缀（L0 静态内核 / L1+L2 会话前缀）」，新增独立的「轮次运行时上下文预览」只读区展示 `preview.turnContextPreview` 并说明其随用户消息按变更增量注入、不进入 System Prompt；更新按层 Token 分布项以清晰展示工作区上下文。
  - 在设置页「指令与技能」的全局设置区接入 `extendedPromptCacheTtl` 开关（经既有 `update_prompt_settings` 与 `use-prompt-assets` 乐观状态机读写），明确说明仅影响 Anthropic 1h（写价 2x）与 OpenAI 新代付费 12h，OpenAI 免费 24h 模型默认自动开启。
  - 同步补充/更新相关组件单测与 `tauri-mock` 夹具，不触及后端契约。
- 不做：
  - 不修改任何 Rust crate 或 IPC 命令契约（已由 `T-163` 完成）。
  - 不新增顶级设置分类或独立导航入口。

## 行为规格
1. 给定打开「生效提示词与诊断」对话框，当预览数据返回时，主正文区展示 `static` 与 `session` 两段不可变系统前缀折叠面板，并在其下方独立展示 `turnContextPreview` 折叠/只读区及“仅在变化时随用户消息注入，不破坏前缀缓存”说明。
2. 给定打开「设置 → 指令与技能」，当用户切换「延长缓存保留」开关时，调用 `update_prompt_settings` 持久化 `extendedPromptCacheTtl` 并在成功/失败时正确更新或回滚状态。

## 验收项
| id | 描述 | 检查命令 |
|---|---|---|
| A1 | 前端类型检查、ESLint（含 `design-guard` 零未豁免报错）与组件单测通过 | `bun run typecheck; bun run lint; bun run test` |
| A2 | 亮/暗双模式核对 `docs/design/anti-patterns.md` 第 2 节视觉规范无溢出或对比度缺陷 | 内置浏览器 / `E2E_SCREENSHOTS=1` 验收 |
| A3 | 仓库门禁全绿 | `python harness/bin/hx.py gate` |

## 设计要点
前端消费 `T-163` 已落地的 `EffectivePromptPreviewDto.turnContextPreview`、`SystemPromptBreakdownDto.workspaceContextTokens` 与 `PromptSettingsDto.extendedPromptCacheTtl`（详见 [ADR-0033](../architecture/adr/0033-prompt-caching-architecture.md)）。

## 待澄清
无。
