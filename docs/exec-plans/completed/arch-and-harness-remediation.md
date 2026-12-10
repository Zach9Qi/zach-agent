---
status: done
updated: 2026-12-10
---

# 执行计划：全仓代码结构与 Harness 体系完整治理

## 目标与完成标准

针对 2026-12-10 全仓架构与 Harness 审计暴露的 4 大类、26 项结构债，按 [ADR-0024](../../architecture/adr/0024-headless-agent-runtime-and-turn-outcomes.md) 与 [mechanical-guards.md](../../quality/mechanical-guards.md) 分 4 阶段（Wave 0～3、共 10 个独立 PR）完成彻底治理，遵循**先补门禁漏洞、再重组结构、最后等价瘦身测试**的顺序，全程不降低代码与测试约束力。

完成标准：
- **Harness 闭环**：[mechanical-guards.md](../../quality/mechanical-guards.md) 12 条机械规则 100% 落地，零永久免检豁免，合并 `src-tauri/tests/` 重复词法器为单份共享模块，清口 `harness-backlog.md` 可机械化条目。
- **后端薄壳与无哨兵 Schema**：`crates/agent-runtime` 独立无头编译（零 Tauri/钥匙串/SQLite 生产依赖），`src-tauri/src/` 缩至约 800 行纯桌面壳；SQLite Schema v6 以显式 `turn_outcomes` 取代 `StepTrace::boundary`；Rust 生产文件全部 ≤ 650 行，0 处生产 `#[allow(clippy::too_many_lines)]`，超 250 行内联测试全部迁出。
- **前端分层与组件达标**：新增 `src/shared/` 与 `src/dev/`（迁移 `design-specimen`），全仓 TSX 满足 `G-06`（`useState`/`useRef` ≤ 8、`Props` ≤ 15），解耦 `src/app/hooks/` 共享可变 Ref 蜘蛛网，清零 9 个死导出与退化 barrel。
- **测试去重与文档归零**：合并 3,134 行双份 Tauri IPC Mock、拆分 2,250～6,843 行巨型测试文件与 28 个超 200 行测试函数、清理锁死样式类名的脆测；`harness/arch-baseline.json` 清零，`overview.md` 与 `ADR-0021`/`ADR-0024` 同步收口，全量 `hx gate` 与 `E2E_ALL_SCHEMES=1` 双模式验收通过。

## 任务拆分

按项目流程，高风险规划单批立项不超过 3 份 spec（本批冻结 Wave 1 后端 3 份高风险规格 `T-074`～`T-076`）；Wave 0 属 `harness` 批次不占用功能任务号；Wave 2 与 Wave 3 的 `medium`/`low` 任务按“spec 与实现同 PR”原则在进入对应阶段时取号立项（下一可用编号 `T-077`）。

| 阶段 / 批次 | 任务与范围 | 依赖 | 风险 | 状态 |
|---|---|---|---|---|
| Wave 0 · PR-01 | 修复 `test-waivers.json` 永久免检、`ci.yml` 非 PR 全量 `slop`、`ci_scope.py`、`CODEOWNERS`、三 CLI 守卫对齐、拆分 `arch.py` 与 `H-037`/`H-042`/`H-044`/`H-048` 收口 | - | harness | done（PR #149 `193f739`） |
| Wave 0 · PR-02 | 补齐 `G-06`/`G-10`（`arch-guard.js`）、`G-09`（双端枚举扫描 + CSS 渐变 `H-040`）、`G-12`（生产 `let_underscore_must_use` + `lock_unpoisoned`）、合并 4 套 Rust 词法器、拆分 `layering.test.ts` 与死导出/死 Token（`H-045`）及 `H-036`/`H-043`/`H-049` | PR-01 | harness | done |
| Wave 1 · PR-03 | [T-074](../../specs/T-074-backend-primitives-dedup-and-split.md)：拆解 6 个 Rust 超大生产文件清零基线与 3 处 `too_many_lines`、三协议 Provider 去重、下沉路径等价辅助、迁出 12 处超长内联测试 | PR-02 | high | done |
| Wave 1 · PR-04 | [T-075](../../specs/T-075-extract-headless-agent-runtime.md)：按 `ADR-0024` 抽离无头 `crates/agent-runtime`（含运行期审批子域统一收口），`src-tauri` 回归纯桌面薄壳 | T-074 | high | done |
| Wave 1 · PR-05 | [T-076](../../specs/T-076-schema-v6-turn-outcomes-and-remove-boundary-sentinel.md)：Schema v6 显式 `turn_outcomes` 表与 SPI，移除 `StepTrace::boundary` 哨兵与 `is_step_boundary_marker` | T-075 | high | done（PR #154 `54df7d7`） |
| Wave 2 · PR-06 | [T-077](../../specs/T-077-fe-layering-and-dead-exports.md)：前端 `shared`/`dev-only` 分层落地、`ipc-app-info` 与 `"running"` 态分离、迁出 `design-specimen`、清零死导出/死 Token 与跨模块重复纯逻辑（含 `test-waivers` 须人类合并） | PR-02 | high | done（PR #155 `11c7168`） |
| Wave 2 · PR-07 | [T-079](../../specs/T-079-fe-hooks-and-components-split.md)：重构 `src/app/hooks/` 状态网、拆解 `ModelSwitcher`/`ProviderProfileDialog`/`ChatWorkspace`/`SettingsView` 达标 `G-06` 并清零 `arch-baseline.json`、`src/features/chat/` 子域建目录 | PR-06 | medium | done（PR #157 `1a0d268`） |
| Wave 3 · PR-08 | [T-080](../../specs/T-080-fe-mock-unification-and-test-split.md)：抽 `src/test/tauri-mock-core.ts` 合并双份 3,134 行 Tauri Mock、`e2e/helpers.ts`、改写前端/E2E 锁类名脆测与等价精简重复 Mock E2E、拆分巨型前端单测与 E2E 文件 | PR-07 | medium | done（PR #158 `dae92eb`） |
| Wave 3 · PR-09 | [T-078](../../specs/T-078-rust-integration-tests-split.md)：抽共享 HTTP/SSE Mock 夹具、拆解后端 5 个巨型集成测试与超长测试函数、移除测试入口一刀切 `#![allow(clippy::too_many_lines)]` | T-076 | medium | done（PR #156 `20cdb75`） |
| Wave 3 · PR-10 | [T-081](../../specs/T-081-arch-remediation-closure.md)：同步 `overview.md`、`ADR-0021`/`ADR-0024` 状态转 `accepted`、核验 `arch-baseline.json` 清零并完成全量 4 域门禁与 `E2E_ALL_SCHEMES=1` 双模式验收 | PR-08, PR-09 | medium | done |

## 决策日志

- 2026-12-10（人类拍板定稿 3 项核心架构决策，沉淀于 [ADR-0024](../../architecture/adr/0024-headless-agent-runtime-and-turn-outcomes.md)）：
  1. 抽离独立无头 `crates/agent-runtime`，让 `src-tauri` 回归约 800 行纯桌面壳，具备未来独立编译 CLI/Server 能力。
  2. 保留 `design-specimen` 零误报视觉标尺价值，将其从 `src/features/` 迁至独立的 `src/dev/design-specimen/` 并设 ESLint `dev-only` 隔离层，删除其高耦合自测 `DesignSpecimen.test.tsx`。
  3. 趁首个正式版本前（不做旧库迁移），将 `StepTrace::boundary` 哨兵行清理纳入 Wave 1 独立批次（`T-076`，Schema v6 显式 `turn_outcomes` 表）。
- 2026-12-10：Wave 0 合并后，Wave 1（后端 `T-074`～`T-076`）与 Wave 2（前端 PR-06～PR-07）互不相交，可按需通过 `git worktree` 并行推进；每合并 1 个 PR 后压缩或新开会话控制上下文。

## 进展

- 2026-12-10：完成全仓结构与 Harness 审计，并合并 Wave 0 PR-01（PR #149 `193f739`）。
- 2026-12-10：落盘本执行计划、[ADR-0024](../../architecture/adr/0024-headless-agent-runtime-and-turn-outcomes.md) 与 Wave 1 首批高风险规格（`T-074`～`T-076`）。
- 2026-12-10：完成 Wave 0 PR-02，12 条机械规则（`G-01`～`G-12`）100% 落地闭环，合并 `src-tauri/tests/` 4 套 Rust 词法器、拆分 `layering.test.ts` 并收口 `H-036`/`H-040`/`H-043`/`H-045`/`H-049`。
- 2026-12-10：完成 Wave 1 PR-03（`T-074`），清零 Rust 侧 `max_prod_lines`、`allow_too_many_lines` 与 `crates/` 内 17 处超长内联测试基线，下沉路径等价辅助至 `workspace-sandbox`，收敛三协议共享编码/Wire/流建连样板至 `provider-common` 并补充 G-07/G-08 反复制守卫。
- 2026-12-10：完成 Wave 1 PR-04（`T-075`），新建无头 `crates/agent-runtime`（定义 `StreamSink`、重组 `ChatRuntime` 为 4 个子状态、统一 `approval/{mod,session,assembly}` 并复用 `security_redact::LineRedactor`），`src-tauri/src/` 收敛为 5 个纯桌面壳文件（644 生产行），清零 `max_inline_test_lines` 基线并补齐 `agent-runtime`/`approval-policy` 依赖闭包与 `G-11` 守卫。
- 2026-12-10：完成 Wave 1 PR-05（`T-076`，PR #154 `54df7d7`），引入 SQLite Schema v6 显式 `turn_outcomes` 表与 SPI，彻底移除 `StepTrace::boundary` 哨兵与 `is_step_boundary_marker`。
- 2026-12-10：完成 Wave 2 PR-06（`T-077`，PR #155 `11c7168`），落地前端 `shared` 与 `dev-only`（仅 `src/app/App.tsx` 动态加载）分层并收紧 `lib` 零 `types` 依赖，规范 `ipc-app-info.ts` 并分离 `"running"` 前端态，迁出 `design-specimen` 至 `src/dev/`，清零死导出/退化 barrel/死 CSS Token 并抽取 6 处跨模块纯逻辑。
- 2026-12-10：完成 Wave 2 PR-07（`T-079`，PR #157 `1a0d268`），以 `workbench-coordinator` 窄端口解耦 `src/app/hooks/` 状态网，拆解 `ProviderProfileDialog`/`ModelSwitcher`/`ChatWorkspace`/`SettingsView` 达标 `G-04`/`G-06` 并彻底清零 `harness/arch-baseline.json`，将 `src/features/chat/` 整理为 6 个无环子目录。
- 2026-12-10：完成 Wave 3 PR-09（`T-078`，PR #156 `20cdb75`，与前端线并行推进），抽取两处 `tests/common/http_mock.rs` 共享 HTTP/SSE Mock 夹具，将 5 个巨型后端集成测试拆分为 5 个薄入口 + 36 个子模块（全部 ≤ 780 行，最长 `chat_bridge/streaming_and_errors.rs` 为 778 行、零删测试文件），清零全部测试入口 `too_many_lines` 豁免，全工作区 Rust 测试用例由 619 增至 695 项全通过。
- 2026-12-10：完成 Wave 3 PR-08（`T-080`，PR #158 `dae92eb`），抽取单核 `src/test/tauri-mock-core.ts` 合并双份 3,134 行 Tauri Mock（净减 627 行）并新增 `e2e/helpers.ts`，将 5 个巨型前端单测/E2E 拆分至全部 ≤ 800 行（零删测试文件），改写锁 Tailwind/lucide 类名脆测并等价精简 5 项重复纯 Mock E2E。
- 2026-12-10：完成 Wave 3 PR-10（`T-081`），同步 `overview.md`，将 `ADR-0021`/`ADR-0024` 转为 `accepted`，核验 `arch-baseline.json` 清零并完成全量 4 域门禁与 `E2E_ALL_SCHEMES=1` 亮/暗双模式验收，归档本计划至 `completed/`。
