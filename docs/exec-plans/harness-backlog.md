---
status: active
updated: 2026-12-15
---

# harness 改进清单

代理对 harness（钩子守卫、机械检查、git 钩子、CI、模板、子代理 prompt）的改进建议写在这里。里程碑中途只修阻塞性 bug，其余改进记入本表，里程碑结束时统一处理并单独开 PR。

每条写清：现象（附 PR、CI 运行或命令输出里的证据）、建议的机械化方案，以及**替换/删除什么**（写不出来默认只记录不实施）。同一问题出现两次以上才值得改 harness。

已修复条目归档于 [completed/harness-changelog.md](completed/harness-changelog.md)（下一可用编号：`H-075`）。

| 编号 | 现象 | 证据 | 建议 | 替换/删除 | 状态 |
|---|---|---|---|---|---|
| H-074 | 多 worktree 的预研启动和过期判断依赖主控人工协调 | #306 引入并发三档，#307、#308 都有修复提交和约 6 分钟 CI；`handoff.py` 仅检查预研文件存在 | 按 [Harness v4 迁移计划](active/harness-v4-migration.md) 回放版本变化、验证事件调度，随后分批迁移 Rust 工具链 | 替代手动轮询、重复调研和已证明等价的 Python 执行入口 | 里程碑收尾后立项 |
| H-057 | `frontend-hygiene.test.ts` 的 `scanDeadExports` 仅追踪文件级 `import` 绑定，若把未消费的服务导出收拢到 Hook 返回对象属性中（且全仓无调用点读取该属性），不会触发死导出告警 | T-089 第 1 轮独立审查 `minor` / `gate_gap`（`src/app/hooks/use-workbench-controller.ts:228` 预挂 `terminalActions` 返回属性） | 在 `frontend-hygiene.test.ts` 扩展返回对象字段引用检查或服务层实调点守卫，识别仅被重包进未读 Hook 字段的间接保活导出（如后续再次出现同类预挂模式时实施） | 无（纯增量守卫；先记录，出现 2 次以上再实施） | 待观察 |
| H-059 | 给既有异步 Hook 补加 `setTimeout` 防抖后，原有使用真实时钟与 `waitFor` 的在途串行合并/卸载清理用例可能碰巧等满真实防抖窗口而继续通过，掩盖分支未命中问题 | `fix/window-resize-black-bar` 首轮审查 `major` / `gate_gap`（`WindowChrome.test.tsx:127,171` 在引入 80ms 防抖后未命中 `pending=true` 与 `clearResizeTimer()`） | 约定或通过审查清单/测试助手要求涉及 `setTimeout` 防抖/节流的 Hook 单测统一使用 `vi.useFakeTimers()` 推进虚拟时间断言分支 | 无（待同类防抖 Hook 再次出现时纳入静态或评审清单约束） | 待观察 |
| H-065 | `frontend-hygiene.test.ts` 的 `scanDeadExports` 不追踪对象字面量属性及 `src/test/` 内嵌夹具状态，精简测试或假后端时易残留未读 mock 状态字段（如未消费的 `invalidWorkspaces`） | `PR #250` 独立审查 `minor` / `gate_gap`（`e2e/tauri-mock.ts`、`src/test/tauri-mock/{types,router}.ts` 遗留死字段） | 评估在 `frontend-hygiene` 或按需 CI 脚本中接入轻量死代码/死属性扫描（如 `knip` 聚焦 `src/test/` 与 `src/`），清理零引用的 mock 字段与测试夹具导出 | 替代手工排查 mock 类型遗留字段 | 待观察 |
| H-066 | 部分功能单测绕过共享 `src/test/tauri-mock-core.ts`，直接给 `window.__TAURI_INTERNALS__` 赋值私有替身，且 `__TAURI_INTERNALS__` 与 `__TAURI_EVENT_PLUGIN_INTERNALS__` 注入分散在多份测试助手中，新增或改造 Tauri 原语时易出现部分测试桩漏同步 | `docs/adr-0031-minimal-image-pipeline` 独立审查 `major` / `gate_gap`（`src/features/chat/image-attachments.test.tsx:83-100`、`src/app/tests/desktop-harness.test.helper.ts:504-518`） | 收拢 `__TAURI_INTERNALS__` 与 `__TAURI_EVENT_PLUGIN_INTERNALS__` 到单一共享辅助函数 `installTauriTestBridge(win, core)`，并在 `harness/eslint/test-guard.js` 禁止测试文件直接手写 `window.__TAURI_INTERNALS__` 赋值（里程碑收尾统一处理） | 替代散落在 feature/app 测试中的私有 `__TAURI_INTERNALS__` 替身 | 待观察 |
| H-067 | Mock HTTP 队列耗尽后端口直接关闭会导致非预期上游请求因 TCP 拒连而表现为 `RunFinished(Failed)`；若失败路径测试仅断言 `Failed` 而未校验 `error.code` 或在队列末尾设哨兵回复，会掩盖前置拦截未触发的假阳性 | `T-136` 首轮独立审查 `major` / `gate_gap`（`crates/agent-runtime/tests/chat_bridge/image_attachments.rs:1777` 与 `crates/agent-runtime/tests/common/http_mock.rs:319-321`） | 为 `http_mock` 增加期望后续零请求的哨兵模式或统计连接拒收/额外访问，并在集成测试断言 `RunFinished(Failed)` 时要求同时校验 `error.code`（待再次出现同类端到端假阳性后实施） | 替代仅靠手工补尾部 `MockReply` 与人工检查 `error.code` | 待观察 |
| H-068 | `hx check docs` 当前仅校验 Markdown 链接目标，不校验 `docs/specs/T-*.md` 正文反引号内引用的仓库源码/测试文件路径是否仍存在（可能误引用已删除的历史测试文件） | `docs/adr-0032-prompt-and-skill-specs` 首轮独立审查 `major` / `gate_gap`（`T-150` 误引已于 `53ce76c` 删除的 `src-tauri/tests/layering.rs`） | 在 `hx check docs` 中对活跃（`status: todo/doing`）spec 的验收集与改动范围中明确出现的 `src-tauri/tests/*.rs`、`crates/*/tests/*.rs` 等既有文件路径做存在性提醒（排除标记为“新增”的路径；待里程碑收尾评估实施） | 替代人工逐条核对 spec 中引用的既有测试文件路径 | 待观察 |
| H-072 | `hx check docs` 当前对涉及 `AgentEvent`/`Storage` 的 `high` 风险 spec 发出提醒，但不提醒改动既有历史投影或契约模块（如 `session_projection.rs`）时核对是否演进取代旧 ADR 与既有用例断言 | `docs/adr-0034-resilience-and-run-control` 首轮独立审查 `major` / `gate_gap`（`T-167` 初稿忽略较早 `run_id` 存根条款与 `ADR-0017` 及 `step_alignment.rs:196-426` 3 项既有测试冲突） | 在 `hx check docs` 扩展对提及 `session_projection` 等核心投影/契约模块的 `high` 风险 spec 提醒核对既有 ADR 与回归用例（待同类问题出现 2 次以上后于里程碑收尾实施） | 无（增量提醒，替代纯人工回溯旧 ADR 回归断言） | 待观察 |
| H-073 | `harness/bin/lib/test_guards.py` 当前不扫描 `crates/*/tests/` 中单个 `#[test]` / `#[tokio::test]` 函数体行数上限，易出现数百行串行多幕“巨型集成测”绕过精简测试准则 | `T-167` 首轮独立审查 `minor` / `gate_gap`（`crates/agent-runtime/tests/chat_bridge/cancel_and_panics.rs:853` 出现 301 行与 550 行串行多幕测试函数） | 在 `harness/bin/lib/test_guards.py` 增加对 `crates/*/tests/` 单个 `#[test]` / `#[tokio::test]` 函数体行数上限扫描（配棘轮基线拦截新增超长测例，里程碑收尾统一处理） | 替代纯人工在审查中逐个核对 Rust 集成测试函数体长度 | 待观察 |
