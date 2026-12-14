---
status: active
updated: 2026-12-14
---

# harness 改进清单

代理对 harness（钩子守卫、机械检查、git 钩子、CI、模板、子代理 prompt）的改进建议写在这里。里程碑中途只修阻塞性 bug，其余改进记入本表，里程碑结束时统一处理并单独开 PR。

每条写清：现象（附 PR、CI 运行或命令输出里的证据）、建议的机械化方案，以及**替换/删除什么**（写不出来默认只记录不实施）。同一问题出现两次以上才值得改 harness。

已修复条目归档于 [completed/harness-changelog.md](completed/harness-changelog.md)（下一可用编号：`H-072`）。

| 编号 | 现象 | 证据 | 建议 | 替换/删除 | 状态 |
|---|---|---|---|---|---|
| H-057 | `frontend-hygiene.test.ts` 的 `scanDeadExports` 仅追踪文件级 `import` 绑定，若把未消费的服务导出收拢到 Hook 返回对象属性中（且全仓无调用点读取该属性），不会触发死导出告警 | T-089 第 1 轮独立审查 `minor` / `gate_gap`（`src/app/hooks/use-workbench-controller.ts:228` 预挂 `terminalActions` 返回属性） | 在 `frontend-hygiene.test.ts` 扩展返回对象字段引用检查或服务层实调点守卫，识别仅被重包进未读 Hook 字段的间接保活导出（如后续再次出现同类预挂模式时实施） | 无（纯增量守卫；先记录，出现 2 次以上再实施） | 待观察 |
| H-059 | 给既有异步 Hook 补加 `setTimeout` 防抖后，原有使用真实时钟与 `waitFor` 的在途串行合并/卸载清理用例可能碰巧等满真实防抖窗口而继续通过，掩盖分支未命中问题 | `fix/window-resize-black-bar` 首轮审查 `major` / `gate_gap`（`WindowChrome.test.tsx:127,171` 在引入 80ms 防抖后未命中 `pending=true` 与 `clearResizeTimer()`） | 约定或通过审查清单/测试助手要求涉及 `setTimeout` 防抖/节流的 Hook 单测统一使用 `vi.useFakeTimers()` 推进虚拟时间断言分支 | 无（待同类防抖 Hook 再次出现时纳入静态或评审清单约束） | 待观察 |
| H-065 | `frontend-hygiene.test.ts` 的 `scanDeadExports` 不追踪对象字面量属性及 `src/test/` 内嵌夹具状态，精简测试或假后端时易残留未读 mock 状态字段（如未消费的 `invalidWorkspaces`） | `PR #250` 独立审查 `minor` / `gate_gap`（`e2e/tauri-mock.ts`、`src/test/tauri-mock/{types,router}.ts` 遗留死字段） | 评估在 `frontend-hygiene` 或按需 CI 脚本中接入轻量死代码/死属性扫描（如 `knip` 聚焦 `src/test/` 与 `src/`），清理零引用的 mock 字段与测试夹具导出 | 替代手工排查 mock 类型遗留字段 | 待观察 |
| H-066 | 部分功能单测绕过共享 `src/test/tauri-mock-core.ts`，直接给 `window.__TAURI_INTERNALS__` 赋值私有替身，且 `__TAURI_INTERNALS__` 与 `__TAURI_EVENT_PLUGIN_INTERNALS__` 注入分散在多份测试助手中，新增或改造 Tauri 原语时易出现部分测试桩漏同步 | `docs/adr-0031-minimal-image-pipeline` 独立审查 `major` / `gate_gap`（`src/features/chat/image-attachments.test.tsx:83-100`、`src/app/tests/desktop-harness.test.helper.ts:504-518`） | 收拢 `__TAURI_INTERNALS__` 与 `__TAURI_EVENT_PLUGIN_INTERNALS__` 到单一共享辅助函数 `installTauriTestBridge(win, core)`，并在 `harness/eslint/test-guard.js` 禁止测试文件直接手写 `window.__TAURI_INTERNALS__` 赋值（里程碑收尾统一处理） | 替代散落在 feature/app 测试中的私有 `__TAURI_INTERNALS__` 替身 | 待观察 |
| H-067 | Mock HTTP 队列耗尽后端口直接关闭会导致非预期上游请求因 TCP 拒连而表现为 `RunFinished(Failed)`；若失败路径测试仅断言 `Failed` 而未校验 `error.code` 或在队列末尾设哨兵回复，会掩盖前置拦截未触发的假阳性 | `T-136` 首轮独立审查 `major` / `gate_gap`（`crates/agent-runtime/tests/chat_bridge/image_attachments.rs:1777` 与 `crates/agent-runtime/tests/common/http_mock.rs:319-321`） | 为 `http_mock` 增加期望后续零请求的哨兵模式或统计连接拒收/额外访问，并在集成测试断言 `RunFinished(Failed)` 时要求同时校验 `error.code`（待再次出现同类端到端假阳性后实施） | 替代仅靠手工补尾部 `MockReply` 与人工检查 `error.code` | 待观察 |
| H-068 | `hx check docs` 当前仅校验 Markdown 链接目标，不校验 `docs/specs/T-*.md` 正文反引号内引用的仓库源码/测试文件路径是否仍存在（可能误引用已删除的历史测试文件） | `docs/adr-0032-prompt-and-skill-specs` 首轮独立审查 `major` / `gate_gap`（`T-150` 误引已于 `53ce76c` 删除的 `src-tauri/tests/layering.rs`） | 在 `hx check docs` 中对活跃（`status: todo/doing`）spec 的验收集与改动范围中明确出现的 `src-tauri/tests/*.rs`、`crates/*/tests/*.rs` 等既有文件路径做存在性提醒（排除标记为“新增”的路径；待里程碑收尾评估实施） | 替代人工逐条核对 spec 中引用的既有测试文件路径 | 待观察 |
| H-071 | `src/styles.css` 在 `@theme` 清空默认色板后，生产 TSX 若误写未声明语义颜色类（如 `bg-surface-muted`、`border-border`），TS/ESLint 均不报错，编译期生成透明背景或暗色模式下退回 `currentColor` 刺眼边框 | `T-161` 首轮独立审查 `major` / `gate_gap`（`PresetsAndProfileView.tsx:234`、`RulesView.tsx:103`、`PromptAssetsSection.tsx:36`） | 在 `src/test/frontend-hygiene.test.ts`（或 `harness/eslint/design-guard.js`）增加校验：生产 TSX 类名中引用的语义颜色后缀必须存在于 `src/styles.css` `@theme` 声明集或 Tailwind 内置关键字白名单（`transparent`/`current`/`inherit`）内 | 替代人工目视与截图逐处排查幽灵颜色类 | 待观察 |
