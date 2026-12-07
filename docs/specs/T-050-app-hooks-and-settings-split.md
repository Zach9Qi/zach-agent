---
status: doing
updated: 2026-12-07
task: T-050
---

# T-050 拆分 App.tsx 为领域 hooks 与薄壳、拆分设置域组件

## 目标

在保持全部前端交互、多会话并发流式生成、工作区与审批状态机、设置项管理及亮/暗双模式视觉表现零回归的前提下，将 `src/app/App.tsx` 拆分为职责清晰的单向领域 hooks（`src/app/hooks/*`）与薄壳，并将 `ProviderProfilesSection.tsx`、`SecurityPolicySection.tsx` 与 `SettingsView.tsx` 拆分为高内聚子模块，消除剩余前端上帝文件与单组件状态膨胀。

## 范围

- 做：
  - 将 `src/app/App.tsx`（1482 行、27 `useState`、15 `useRef`）拆分为 `src/app/hooks/` 领域模块与薄壳组件：
    - `src/app/hooks/session-helpers.ts`：纯 TS 内部类型（`SessionTranscriptState`、`SessionRunState`、`SessionTerminalSnapshot`、`SessionCoord`、`RunRegistry`）与纯函数（`detectFallbackPlatform`、`deriveTitleFromContent`、`deriveSessionTitle`、`sortSessionsByRecency`、`mergeInitialSessionsList`、`mergeDetailWithTerminal`、`clearMissingApiKeyError`、`omitRecordKey`、`computeRecentWorkspaces`）；
    - `src/app/hooks/use-runtime-settings.ts`：桌面冷启动并行读取 `runtimeStatus`/`securityPolicy`、更新 `activeProfile` 后经回调清理 `MISSING_API_KEY` 错误，以及 Provider/Model/ReasoningEffort/MaxSteps/SecurityPolicy 写操作封装；
    - `src/app/hooks/use-session-approvals.ts`：按会话维护审批卡片列表，提供 `handleResolveApproval`、流事件更新（`recordApprovalRequested`、`recordApprovalResolved`、`abortRunApprovals`）及切会话/删会话清理（`pruneStaleApprovals`、`clearSessionApprovals`）；
    - `src/app/hooks/use-session-workspace.ts`：管理新建空白会话待绑定工作区、历史选区列表、`recentWorkspaces` 派生、IPC 目录选择与会话工作区绑定/清除；
    - `src/app/hooks/use-chat-sessions.ts`：管理会话列表冷启动合并与刷新、新建会话、选中与详情拉取（含后台运行态保护与终态快照合并）、重命名、删除及草稿/转录状态；
    - `src/app/hooks/use-chat-stream-runner.ts`：管理多会话后台并发流生命周期、`FrameBatcher` 工具输出增量合批、事件分发状态机（含 `_exhaustive: never` 穷尽检查）、`onAck` 焦点接管与延迟取消、`Escape` 停止监听及卸载中止清理；
    - `src/app/App.tsx`：收缩为工作台导航壳（主题、视图切换、侧栏折叠、`DesignSpecimen` dev-only lazy 分支）与单向 Hook 装配层，保持 `export function App()` 与 `DesignSpecimen` 源码形态不变。
  - 拆分 `src/features/settings/ProviderProfilesSection.tsx`（1119 行、13 `useState`）为 5 个子模块并保持对外 `ProviderProfilesSection` 与 `ProviderProfilesSectionProps` 不变：
    - `src/features/settings/provider-profile-draft.ts`：协议选项常量、`ProfileDraft` 类型与纯表单/校验/payload 构造函数；
    - `src/features/settings/ProviderModelsGroup.tsx`：弹窗内“可用模型”分组（同步触发、手动添加、关键字筛选与首选模型列表），局部持有 `manualModelInput` 与 `modelFilter`；
    - `src/features/settings/ProviderProfileDialog.tsx`：新增/编辑连接配置 `<Dialog size="lg">`，随 `draft` 开关挂载卸载自然销毁明文密钥与局部报错/反馈态；
    - `src/features/settings/ProviderDeleteDialog.tsx`：删除配置二次确认 `<Dialog size="sm">`（默认焦点落“取消”）；
    - `src/features/settings/ProviderProfilesSection.tsx`：列表展示、快速启用与弹窗调度壳组件。
  - 拆分 `src/features/settings/SecurityPolicySection.tsx`（860 行、9 `useState`）为 4 个子模块并保持对外 `SecurityPolicySection` 与 `SecurityPolicySectionProps` 不变：
    - `src/features/settings/security-policy-draft.ts`：内置工具/动作/风险级别选项常量、`RuleDraft` 类型、校验与规则摘要纯函数；
    - `src/features/settings/SecurityDeniedPathsGroup.tsx`：敏感路径禁用模式原位增删与恢复默认分组；
    - `src/features/settings/SecurityRuleDialog.tsx`：新增/编辑自定义规则 `<Dialog size="md">`，局部持有草稿与校验错误态；
    - `src/features/settings/SecurityPolicySection.tsx`：默认工具权限、高危基线展示、自定义规则列表与整页持久化保存壳组件。
  - 拆分 `src/features/settings/SettingsView.tsx`（650 行）为 3 个子模块并保持对外 `SettingsView`、`SettingsViewProps`、`SettingsTabId` 不变：
    - `src/features/settings/ExecutionStepsGroup.tsx`：单轮最大步数不限开关与 1–1000 整数校验保存分组；
    - `src/features/settings/SettingsSidebar.tsx`：设置专属左栏（返回按钮、实时搜索框、4 分类垂直 `tablist` 与方向键导航）及共享 `SettingsTabIcon` 组件；
    - `src/features/settings/SettingsView.tsx`：顶层 Tab/搜索协调壳与右侧 640px 面板装配。
  - 在 `src/test/layering.test.ts` 补充 T-050 定向体量核验（目标生产文件有效行数 ≤ 650）与组件状态/Ref 核验（目标 TSX 组件 `useState <= 8`、`useRef <= 8`，配正反样例自检）。
  - 为抽离的纯逻辑模块（`session-helpers.ts`、`provider-profile-draft.ts`、`security-policy-draft.ts`）补充独立单元测试。
- 不做：
  - 不改动 Rust 后端代码、SQLite Schema v4 或 IPC 黄金夹具 `src/test/fixtures/session-ipc-golden.json`。
  - 不修改 `ChatWorkspaceProps`、`SidebarProps`、`SettingsViewProps`、`ProviderProfilesSectionProps`、`SecurityPolicySectionProps` 的既有公开签名。
  - 不改动 `harness/` 门禁脚本与规则（`G-04`/`G-05`/`G-06`/`G-10`/`G-12` 按 [mechanical-guards.md](../quality/mechanical-guards.md) 第五节走独立 harness PR）。
  - 不削弱或删减任何既有前端单测、契约测试或 E2E 断言。

## 行为规格

- 给定 `src/app/App.tsx` 拆分后的薄壳与 `src/app/hooks/*`，当执行冷启动列表合并、新建会话与未 ack 并发切换、后台流式生成期间切会话/切设置、审批请求/提交/中止与切回旧会话清理、工作区绑定与错误清除、`Escape` 停止与卸载中止时，全部状态转换与既有 `App.test.tsx` 断言行为完全一致。
- 给定 `ProviderProfilesSection`、`SecurityPolicySection`、`SettingsView` 拆分后的全部子模块，当打开/关闭配置编辑弹窗、删除确认弹窗（默认聚焦“取消”）、自定义规则弹窗（弹窗内 `Escape` 先关 `Select` 不关弹窗）、搜索设置项、切换 Tab 保留未保存草稿、保存或清除密钥时，全部交互与既有 `SettingsView.test.tsx`、`settings-providers-policy.spec.ts` 行为完全一致；关闭配置编辑弹窗时卸载表单子树并销毁内存中的 `apiKeyInput` 草稿。
- 给定 `src/test/layering.test.ts` 的 `G-02` 零环守卫与 T-050 体量/状态核验，当扫描全仓 `src/` 生产代码时必须零静态运行时循环依赖；当校验 T-050 目标生产文件时有效行数必须全部 `<= 650`，且全部 T-050 目标 TSX 组件单组件 `useState <= 8`、`useRef <= 8`。
- 给定既有亮/暗双模式 E2E 视觉与布局测试，所有样式仍仅使用 `docs/design/tokens.md` 语义类，`design-guard` 零未豁免报错，亮/暗双模式截图无视觉回归。

## 验收项

| id | 描述 | 检查命令 |
|---|---|---|
| A1 | 前端 ESLint（含 `boundaries`、`design-guard`、`react-hooks`、`react-refresh`）与 TypeScript 严格类型检查零警告零错误 | `bun run lint; bun run typecheck` |
| A2 | 分层结构测试（含 `G-02` 零环、T-050 有效行数 ≤ 650 与目标 TSX 组件 `useState`/`useRef` ≤ 8 正反样例及真仓断言）、新增纯逻辑单测与全量前端单元测试零断言删减全绿 | `bun run test` |
| A3 | Playwright 端到端测试（含亮/暗双模式设置页、多协议配置弹窗、规则弹窗、删除确认框与对话流交互）全绿并核验亮/暗截图符合 `docs/design/anti-patterns.md` 第 2 节 | `bun run test:e2e` |
| A4 | 全量本地门禁通过 | `python harness/bin/hx.py gate` |

## 设计要点

- 架构依据：[ADR-0020](../architecture/adr/0020-architecture-boundaries-and-primitives-extraction.md) 第 4 节与 [mechanical-guards.md](../quality/mechanical-guards.md) `G-02`、`G-04`、`G-06`、`G-10`。
- **单向 Hook 装配链**：`WorkbenchShell` 顶层持有两个可变协调引用（`coordRef: SessionCoord` 与 `runsRef: RunRegistry`，严禁在 render 期间读取 `.current`），按严格单向顺序装配 `useSessionApprovals` → `useChatSessions` → `useSessionWorkspace` → `useRuntimeSettings` → `useStickToBottom` → `useChatStreamRunner`，彻底消除双向回调桥接与闭包过期。
- **弹窗按需挂载销毁局部状态**：`ProviderProfileDialog`、`ProviderDeleteDialog`、`SecurityRuleDialog` 均仅在目标草稿/对象非空时挂载（`<Dialog open ... />`）。`src/lib/ui/dialog.tsx` 的 `useEffect` 在卸载 cleanup 阶段同样还原 `previousFocusRef` 与 `document.body.style.overflow`，因此按需挂载既完整保留焦点还原无障碍契约，又从根源消除关闭弹窗后的局部错误、筛选词与明文密钥残留，且无需渲染期 `setState`。
- **React StrictMode 幂等清理**：每个持有 `mountedRef` 的 hook 均在 `useEffect` 正文首行显式置 `mountedRef.current = true`、在 cleanup 置 `false`，防止开发态 StrictMode 二次挂载后卡死为未挂载。
- **Fast Refresh 合规**：所有纯常量/类型/计算函数拆入 `.ts` 模块，所有 `.tsx` 模块只导出 React 组件（及允许的常量），保持 `react-refresh/only-export-components` 零报错。

## 待澄清

无。
