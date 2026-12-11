---
status: active
updated: 2026-12-11
---

# harness 改进清单

代理对 harness（钩子守卫、机械检查、git 钩子、CI、模板、子代理 prompt）的改进建议写在这里。里程碑中途只修阻塞性 bug，其余改进记入本表，里程碑结束时统一处理并单独开 PR。

每条写清：现象（附 PR、CI 运行或命令输出里的证据）、建议的机械化方案，以及**替换/删除什么**（写不出来默认只记录不实施）。同一问题出现两次以上才值得改 harness。

已修复条目归档于 [completed/harness-changelog.md](completed/harness-changelog.md)（下一可用编号：`H-064`）。

| 编号 | 现象 | 证据 | 建议 | 替换/删除 | 状态 |
|---|---|---|---|---|---|
| H-057 | `frontend-hygiene.test.ts` 的 `scanDeadExports` 仅追踪文件级 `import` 绑定，若把未消费的服务导出收拢到 Hook 返回对象属性中（且全仓无调用点读取该属性），不会触发死导出告警 | T-089 第 1 轮独立审查 `minor` / `gate_gap`（`src/app/hooks/use-workbench-controller.ts:228` 预挂 `terminalActions` 返回属性） | 在 `frontend-hygiene.test.ts` 扩展返回对象字段引用检查或服务层实调点守卫，识别仅被重包进未读 Hook 字段的间接保活导出（如后续再次出现同类预挂模式时实施） | 无（纯增量守卫；先记录，出现 2 次以上再实施） | 待观察 |
| H-058 | `src-tauri/tests/ipc_contract/acl.rs` 对 34 项应用命令做了全量正/负向 ACL 遍历，但对 `EXPECTED_WINDOW_PERMISSIONS` 里的窗口/WebView 插件指令只做手写抽检，新增核心权限容易漏补运行期 ACL 集成测试 | `fix/window-resize-black-bar` 首轮审查 `major` / `gate_gap`（新增 `core:window:allow-set-background-color` 与 `core:webview:allow-set-webview-background-color` 时初版漏补 `acl.rs`） | 在 `acl.rs` 维护与 `config_contract.rs` 同步的窗口/WebView 可调用指令清单，新增权限时强制遍历验证 main 本地源放行与辅助窗口/远端 Origin 拒绝 | 替换 `acl.rs` 中零散手写的单条 `plugin:window|*` 断言 | 待观察 |
| H-059 | 给既有异步 Hook 补加 `setTimeout` 防抖后，原有使用真实时钟与 `waitFor` 的在途串行合并/卸载清理用例可能碰巧等满真实防抖窗口而继续通过，掩盖分支未命中问题 | `fix/window-resize-black-bar` 首轮审查 `major` / `gate_gap`（`WindowChrome.test.tsx:127,171` 在引入 80ms 防抖后未命中 `pending=true` 与 `clearResizeTimer()`） | 约定或通过审查清单/测试助手要求涉及 `setTimeout` 防抖/节流的 Hook 单测统一使用 `vi.useFakeTimers()` 推进虚拟时间断言分支 | 无（待同类防抖 Hook 再次出现时纳入静态或评审清单约束） | 待观察 |
| H-060 | 半透明微染类 `bg-accent-soft` + `text-accent` 仅对 `surface-canvas`/`surface-raised` 满足亮色 WCAG AA ≥ 4.5:1，移入较深的 `bg-surface-sidebar` 或 `bg-terminal-bg` 子树时会静默跌破 4.5:1 而无静态拦截 | `feat/workbench-shell-and-terminal-redesign` 首轮审查两处 `major` / `gate_gap`（`App.tsx:260` 顶栏工作区徽标 4.24:1、`TerminalHeader.tsx:126` 未选中 Agent 徽标 4.35:1） | 参照 `H-036` 侧栏禁用 `bg-danger-soft` 规则，在 `design-guard` 扩展 `bg-surface-sidebar` / `bg-terminal-bg` 子树禁用半透明 `bg-accent-soft` + `text-accent`（引导改用不透明 `bg-accent-tint`） | 无（纯增量守卫；待里程碑结束统一排入 `design-guard`） | 待观察 |
| H-061 | 改动 `src/features/chat/timeline/` 视觉结构时，本地 `hx gate` 仅执行静态 `e2e-guards` 且推 PR 前常规只跑 `e2e/smoke.spec.ts`，导致同域 `e2e/step-timeline*.spec.ts` 旧 DOM 断言破坏直到审查或 CI 才暴露 | T-094 首轮审查两处 `major` / `gate_gap`（`e2e/step-timeline.spec.ts:384` 与 `e2e/step-timeline-live.spec.ts:105` 仍断言旧 `$ cmd` / `0px` 边框） | 在 `harness` 或操作手册将 `src/features/chat/timeline/` 改动与定向 `bun run test:e2e -- e2e/step-timeline*.spec.ts` 提示/域映射关联 | 无（纯增量提醒；待里程碑结束统一评估） | 待观察 |
| H-062 | 改动内嵌滚动容器（如 `tool-details.tsx`、`use-stick-to-bottom.ts`）时，仅跑 `e2e/smoke.spec.ts` 与 `e2e/step-timeline*.spec.ts` 会漏检 `e2e/chat-scroll.spec.ts` 对嵌套滚动容器的隔离与滚轮断言 | `feat/inline-terminal-native-ux` 首轮审查 `major` / `gate_gap`（内嵌终端滚动容器由 `[data-live-output]` 迁至 `[data-inline-terminal-viewport]` 后，初版未同步 `e2e/chat-scroll.spec.ts:328-353`） | 在 `docs/runbooks/README.md` 与 `harness` 域映射中将内嵌滚动容器改动（`tool-details.tsx` / `use-stick-to-bottom.ts`）纳入必跑 `e2e/chat-scroll.spec.ts` 触发清单（与改顶层滚动壳层跑 `e2e/smoke.spec.ts` 对等） | 无（与 `H-061` 同属定向 E2E 映射，里程碑结束统一落地） | 待观察 |
| H-063 | `<TextField width="fill" />` 依赖 `flex-1` 生效；若直接放在块级 `<div>`（如 CSS Grid 单元格内未包裹 `flex` 的容器）中，jsdom 与 ESLint 均不报错，真实浏览器下输入框回落默认 `size=20` 宽度并越界重叠 | `feat/model-metadata-ui` 首轮独立审查 `major` / `gate_gap`（`ModelOverrideControl.tsx:194-324` 7 个 `<TextField width="fill" />` 放进块级 `space-y-1` 容器且未加 `min-w-0`，在 4 列网格中重叠溢出） | 在 `harness/eslint/design-guard-jsx.js` 新增规则（并在 `design-guard.test.ts` 补样例）：若 `CONTROL_WIDTH_CLASS.fill` 不含 `w-full`，禁止将 `<TextField width="fill" />` 直接置于非 `flex` / `FieldCluster` 容器内；或在 `control-width.ts` 评估统一补 `w-full` | 无（纯增量守卫；待里程碑结束评估落地） | 待观察 |
