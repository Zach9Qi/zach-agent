---
status: todo
updated: 2026-12-14
task: T-160
---

# T-160：输入舱 `/` 菜单三分组（系统命令 / 快捷模板 / 技能）、模板展开与显式技能调用 UI

## 目标

将输入舱既有的 `/` 斜杠命令浮层（T-121）扩展为「系统命令 / 快捷模板 / 技能」三分组统一入口，支持复用顶部命令胶囊填参展开快捷模板，以及通过 `/skill:<name>` 显式激活普通或 `manual_only` 技能（契约见 [ADR-0032](../architecture/adr/0032-prompt-and-skill-system.md) 第 4、5 节与 [patterns.md](../design/patterns.md) 第 6 节）。

## 范围

- **做**：
  - `src/features/chat/composer/slash-commands.ts`：将静态命令模型扩展为支持三分组（「系统命令」「快捷模板」「技能」）的搜索筛选与匹配逻辑（支持按命令名、展示名与描述即时过滤），实现与后端一致的前端单遍模板预览/展开纯函数（`{{input}}`、`{{date}}`、`{{argName}}`）。
  - `src/features/chat/composer/SlashCommandMenu.tsx`：按三分组清晰渲染分节标题（无匹配项的分组自动隐藏，零空组占位），保持键盘上下/Enter/Tab/Escape 导航与 `shadow-popover` 向上定位。
  - `src/features/chat/composer/ChatComposer.tsx` 与 `use-composer-menus.ts`：
    - 选中「快捷模板」进入既有 `bg-accent-tint` 顶部命令胶囊态（保留空输入 `Backspace`、`Escape`、点 `×` 3 条退出路径）；若模板含自定义 `args` 呈轻量行内参数填充条，提交时单遍展开为最终用户消息原文发送（不进系统提示词）；
    - 选中「技能」进入 `/skill:<name>` 顶部命令胶囊态（支持显式点名 `manual_only` 技能），提交时将所选技能 ID 放入 `SendMessageInput.explicitSkills` 随用户消息发给后端。
  - `src/features/chat/ChatWorkspace.tsx`：按需加载/刷新当前会话作用域（全局 + 当前已信任工作区）的模板与技能列表（调用 `getPromptAssetsSnapshot`）并向 `ChatComposer` 下传；同步 `harness/arch-baseline.json#dead_exports` 移除已消费的 `getPromptAssetsSnapshot`（若与 `T-161` 并行合入，后合入方做 1 行 rebase 对齐）。
- **不做**：
  - 不修改 `src/features/settings/`、`src/app/App.tsx` 与 `PresetSwitcher.tsx`（与 `T-161` 在 Wave 8 双 worktree 并行零冲突）；不修改 Rust 后端与 IPC；不新增 E2E 文件。

## 行为规格

1. **三分组检索与空组收起**：在输入舱键入 `/` 弹出三分组菜单（系统命令含 `/compact`，快捷模板列出已发现模板，技能列出当前可用含 `manual_only` 技能）；继续键入关键字跨三组即时筛选，命数为 0 的分组自动不渲染；若无任何模板与技能则保持仅渲染「系统命令」与 T-121 体验一致。
2. **模板单遍展开与 3 条退出路径**：选中模板后顶部出现 `bg-accent-tint` 胶囊（显示模板标题与 `×`），空输入按 `Backspace`、按 `Escape` 或点击 `×` 均可退出胶囊态；提交时按单遍替换把 `{{input}}`、`{{date}}` 与具名参数展开为用户消息正文发给 `send_message`，且用户消息文本内包含的 `{{...}}` 字面量不被二次替换。
3. **显式技能点名**：选中技能后顶部显示对应技能胶囊，发送消息时将技能 ID 放入 `explicitSkills` 传给 `send_message`；发送成功后清空胶囊态，发送失败保留草稿与胶囊态便于重试。
4. **视觉与无障碍合规**：沿用 `SlashCommandMenu` 与顶部命令胶囊既有语义样式，仅用 [tokens.md](../design/tokens.md) 类与 `~icons/lucide/*` 中性图标，键盘可完整操作，`design-guard` 零违规。

## 验收项

| 编号 | 行为与结果 | 归属层 | 验证命令 |
|---|---|---|---|
| A1 | `/` 三分组筛选、单遍模板变量展开、3 条退出路径与 `/skill:<name>` 携带 `explicitSkills` 发送及失败保稿测试通过 | 前端输入舱单测 | `bun run test -- src/features/chat/composer` |
| A2 | `design-guard` 零违规、前端卫生与全量门禁全绿；基于主会话内置浏览器核对亮/暗双模式 `/` 三分组浮层与顶部胶囊符合 [anti-patterns.md](../design/anti-patterns.md) 第 2 节 | 静态守卫 + 双模式视觉核查 | `bun run lint; bun run test -- src/test/frontend-hygiene.test.ts; python harness/bin/hx.py gate` |

## 设计要点

- **避免重复拉取快照**：`ChatWorkspace` 在会话切换或工作区信任态变更时刷新模板/技能清单（或首次键入 `/` 懒加载并按工作区键缓存），不在每次按键时调用 IPC。
- **Wave 8 并行边界**：本任务全部源码改动位于 `src/features/chat/`，与 `T-161`（`src/features/settings/` + `App.tsx` + `PresetSwitcher.tsx`）零源码冲突。

## 待澄清

- 无。
