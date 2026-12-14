---
status: todo
updated: 2026-12-14
task: T-157
---

# T-157：步骤时间轴与过程叙事流接入 `load_skill` / `read_skill_resource` 技能展示行 UI

## 目标

让内置只读技能工具 `load_skill` 与 `read_skill_resource` 在运行态过程叙事流与终态按步回溯时间轴中以原生语义行自然呈现（如「加载技能：`<展示名>`」「读取技能参考：`<path>`」），并与只读探索簇及历史持久化视图保持视觉同构（契约见 [ADR-0032](../architecture/adr/0032-prompt-and-skill-system.md) 第 4、5 节与 [patterns.md](../design/patterns.md) 第 4 节）。

## 范围

- **做**：
  - `src/shared/builtin-tools.ts`：`BuiltinToolName` 与 `BUILTIN_TOOL_META` 新增 `load_skill`、`read_skill_resource`（归属只读 `exploration` 语义类别，提供清晰中文动词与摘要元数据）。
  - `src/shared/builtin-tool-icons.ts`：为 `load_skill` 与 `read_skill_resource` 绑定中性线性 Lucide 图标（如 `~icons/lucide/book-open`、`~icons/lucide/file-text`，严禁 AI 俗套图标 `sparkles`/`wand`）。
  - `src/features/chat/timeline/tool-presenters.tsx`：新增两项内置工具 presenter：
    - `load_skill`：主摘要呈「加载技能：`<displayName 或 name>`」，展开详情区（`bg-surface-subtle rounded-sm`）按需查看已加载技能正文/元信息，失败态切 `text-danger` 展示拒绝原因（如 `manual_only` 未显式指定）；
    - `read_skill_resource`：主摘要呈「读取技能参考：`<skill>/<path>`」，展开详情区查看参考文本或越界报错。
  - `src/features/chat/timeline/process-projection.ts`：确保无报错的 `load_skill` / `read_skill_resource` 在过程叙事流中平滑接入（单次 `load_skill` 保持清晰可识别节点或合理汇入只读簇摘要计数如「已加载 1 个技能」），报错态独立露出不吞错。
  - 对应时间轴纯逻辑/组件单测（`tool-presenters`、`process-projection`）。
- **不做**：
  - 不改 Rust 后端、IPC、`src/services/`、`src/test/tauri-mock/`（与 `T-159` 在 Wave 7 双 worktree 并行零冲突）；不新增 E2E 文件。

## 行为规格

1. **语义化标题与中性图标**：给定 `toolName === "load_skill"` 且入参 `{ name: "pr-review" }`，时间轴渲染「加载技能：`pr-review`」（若出参元信息含展示名优先显示展示名），使用 `~icons/lucide/book-open` 中性灰图标，不渲染“通用工具”兜底文案或原始内部函数名 `load_skill`。
2. **资源读取与错误露出**：给定 `toolName === "read_skill_resource"` 且入参 `{ skill: "pr-review", path: "references/checklist.md" }`，时间轴渲染「读取技能参考：`pr-review · references/checklist.md`」；当 `status === "error"`（如尝试读取 `scripts/` 或未激活技能被拒）时，图标与报错行切 `text-danger` 且在过程视图中独立露出不被折叠吞没。
3. **流式与历史同构**：流式运行中与从 SQLite 重载历史 Trace 时，两类技能行的呈现结构、折叠行为与指标展示完全一致；仅用 [tokens.md](../design/tokens.md) 语义类，零卡片套卡片与彩色徽章，`design-guard` 零违规。

## 验收项

| 编号 | 行为与结果 | 归属层 | 验证命令 |
|---|---|---|---|
| A1 | `load_skill` / `read_skill_resource` 元数据、presenter 摘要/错误露出与过程叙事流归并逻辑通过 | 前端时间轴单测 | `bun run test -- src/features/chat/timeline` |
| A2 | `design-guard` 零违规与全量门禁全绿；基于主会话内置浏览器核对亮/暗双模式时间轴展开/收折效果符合 [anti-patterns.md](../design/anti-patterns.md) 第 2 节 | 静态守卫 + 双模式视觉核查 | `bun run lint; python harness/bin/hx.py gate` |

## 设计要点

- **单源收敛**：严格复用 `src/shared/builtin-tools.ts` → `builtin-tool-icons.ts` → `tool-presenters.tsx` 单一真相源，不另起分支或复制工具名常量。
- **Wave 7 并行零重叠**：本任务不触及 `src/services/`、`src/types/`、`src/features/settings/` 或任何 Rust crate，可与 `T-159` 并行开发合入。

## 待澄清

- 无。
