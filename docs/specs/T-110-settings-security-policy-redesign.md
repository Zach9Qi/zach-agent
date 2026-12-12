---
status: done
updated: 2026-12-12
task: T-110
---

# T-110 设置页「安全与权限」三分组重构与检索收敛

> 依赖 [T-108](T-108-approval-core-and-ipc-redesign.md) 合并，并与 [T-109](T-109-chat-approval-mode-and-card-ui.md) 并行推进。设计规范引自 [tokens.md](../design/tokens.md)、[anti-patterns.md](../design/anti-patterns.md) 与 [patterns.md](../design/patterns.md)。

## 目标
按苹果风“静谧精密”规范重构 `安全与权限` 设置页（默认权限模式 + 敏感文件保护 + 按工作区持久信任清单查看与单条/清空撤销），清理旧规则/风险等级残留文案与搜索索引，同时保持与对话端任务严格的并行文件隔离。

## 范围与并行文件边界
- **允许修改（严格排他）**：
  - `src/features/settings/**`（如 `SecurityPolicySection.tsx`、`SecurityDefaultModeGroup.tsx`、`SecurityDeniedPathsGroup.tsx` / `SecurityProtectedPathsGroup.tsx`、`SecurityWorkspaceTrustGroup.tsx`、`security-policy-draft.ts`、`settings-index.ts`、`SettingsView.tsx` 及 `src/features/settings/` 下单测）
  - `e2e/settings-providers-policy.spec.ts`、`e2e/smoke.spec.ts`（仅安全 Tab 相关断言）
- **严禁触碰（防与 `T-109` 及基础契约层冲突）**：
  - 严禁修改 `src/features/chat/**`
  - 严禁修改 `src/app/**`、`src/types/**`、`src/services/**`、`e2e/tauri-mock.ts`、`e2e/approval-workspace.spec.ts`、`e2e/step-timeline-live.spec.ts`、`crates/**`、`src-tauri/**`

## 行为规格
1. **三分组极简结构（复用 `SettingsGroup` / `SettingsRow`）**：
   - **默认权限模式**：单行 `SettingsRow`（`新会话默认权限模式`）承载 3 项 `SegmentedControl`（`仅查看` `read_only` / `标准协作` `auto_edit` / `完全自主` `full_auto`，`size="md"` 32px 高），即时保存、并发串行化、失败回滚并内联报错，不堆砌多余解释小字与底层标识符。
   - **敏感文件保护**：分组标题栏右侧放「恢复默认」纯文字按钮；内部提供等宽 `TextField`（`width="fill"`）+「添加」按钮与流式标签胶囊列表（`flex flex-wrap gap-1.5`、`rounded-xs border-hairline bg-surface-raised`），支持增删与一键恢复默认 9 项基线；保留精简一行安全边界事实说明（禁用内部架构词汇）。
   - **工作区持久信任**：按规范化工作区路径分组展示已信任的命令前缀（`shell` + `prefix.join(" ")`）、额外授权目录（`extraDirs`，明确标示只读 / 读写权限等级）与允许的外部工具（`allowedTools`），单条撤销与按工作区一键「清空」统一经专用收缩命令 `revoke_workspace_trust` 提交（不通过 `save_security_policy` 回写 `workspaceTrust`）；空态呈现简明事实文案；严格禁止卡片套卡片、`className` 硬写控件尺寸及使用原生 `<select>`/`<input>`。
2. **检索索引与残留清理**：
   - 更新 `settings-index.ts` 与 `SEARCH_EXAMPLE_KEYWORDS`：清除已作废的「自定义规则」「高风险」「内置工具默认权限」等旧关键词，覆盖「默认权限模式」「仅查看」「标准协作」「完全自主」「敏感文件保护」「工作区信任」「命令前缀」「额外目录」「外部工具」中英文检索词。

## 验收项
| id | 描述 | 检查命令 |
|---|---|---|
| A1 | `SettingsView` 安全页三分组交互、即时保存/失败回滚、工作区信任单条撤销/清空、恢复默认 9 项保护路径及设置搜索索引单测全绿 | `bun run test -- src/features/settings` |
| A2 | 设置页安全策略 E2E 与 `smoke.spec.ts` 安全 Tab 断言全绿 | `bun run test:e2e -- e2e/settings-providers-policy.spec.ts e2e/smoke.spec.ts` |
| A3 | 设计系统守卫与全仓门禁全绿（不引入 `anti-patterns.md` 禁用模式与宽度/配色硬编码） | `bun run test -- src/test/design-guard.test.ts ; python harness/bin/hx.py gate --base main` |
| A4 | 亮/暗双模式核对 `docs/design/anti-patterns.md` 第 2 节（安全页三分组在亮/暗画布下的排版对齐、标签胶囊换行与空/报错态） | 内置浏览器亮/暗双模式核查（或设 `E2E_SCREENSHOTS=1` 跑 `bun run test:e2e -- e2e/settings-providers-policy.spec.ts`） |

## 待澄清
无（核心设计决策已全部拍板，见 [ADR-0028](../architecture/adr/0028-approval-mode-guardrails-and-trust-redesign.md)）。
