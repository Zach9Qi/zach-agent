---
status: done
updated: 2026-12-12
---

# 执行计划：全仓测试体系治理、性能缺陷修复与高风险补盲

## 目标与完成标准

针对 2026-12-12 全仓 4 套测试（Rust 800 用例 / Vitest 1,437 用例 / Playwright E2E 43 用例 / Harness Python 122 用例）深度审计结果，分 6 个独立会话 / PR 依次消除 P0 安全边界缺陷、修复慢测暴露的真实生产性能问题、按 [testing-strategy.md](../../quality/testing-strategy.md) 收敛跨层重复测试并封堵 Harness 门禁盲区。

完成标准：
- **安全与门禁补盲**：封堵 `command-guard`（PowerShell 反引号混淆 + POSIX `$VAR`/`~`/`#` 白名单绕过）、`workspace-sandbox`（Windows NTFS ADS 与尾随 `.`/空格绕过）、`security-redact`（未闭合引号 `O(k * n)` 与 `Bearer` 跨行窃取、流式未闭合引号无限抑制）及 `harness`（子 shell 引号绕过、多级 Rust 测试路径漏检、跨行跳过检测）。
- **生产性能修复与测试加速**：消除 Windows `terminal-pty` 每次命令正常退出与异步 `Drop` 的无意义同步 `taskkill`；修复前端 `ChatMessageList`/`MarkdownContent`/`StepTimeline` 流式全历史重渲染与 `SettingsView` 初始四 Tab 全挂；`cargo test --workspace` 从 `40.64s` 压至 `<= 15s`，Vitest 从 `17.12s` 压至 `<= 10s`，Harness Python 从 `27.96s` 压至 `<= 10s`。
- **过度测试瘦身与覆盖补齐**：将三协议 Provider 公共 HTTP/`list_models` 测试下沉至 `provider-common/tests/`（净减约 3,500 行），去重 `arch-guard`/`design-guard` 与 `bun run lint` 重复全仓扫描，拆解超百行前端多幕剧与类名脆断言，补齐 `XtermViewport`/`terminal-input-filter`/`ErrorBoundary`/`acl.rs` (`H-058`)/`storage-sqlite` 损坏与锁冲突覆盖。

## 任务拆分

按流程，高风险规划单批冻结 `T-100`、`T-101` 两份高风险规格；后续中风险与 Harness 批次按“spec 与实现同 PR”原则在进入对应会话时取号立项（下一可用编号 `T-102`）。

| 批次 | 任务与范围 | 依赖 | 风险 | 状态 |
|---|---|---|---|---|
| Session 1 | [T-100](../../specs/T-100-security-boundary-hardening.md)：后端 P0 安全补洞与补测（`command-guard` / `workspace-sandbox` / `security-redact`） | - | high | done |
| Session 2 | [T-101](../../specs/T-101-pty-perf-and-slow-tests.md)：`terminal-pty` Windows 性能修复与 Rust 终端慢测压降 | - | high | done |
| Session 3 | [T-105](../../specs/T-105-backend-test-convergence-and-gaps.md)：后端过度测试收敛（三协议下沉 `provider-common`、`stream_redact`/策略去重、词法器/`http_mock` 合并）+ `acl`/`keychain`/`storage-sqlite` 补盲 | T-100 | medium | done |
| Session 4 | [T-116](../../specs/T-116-frontend-perf-and-test-gaps.md)：前端真实性能修复（流式 memo、`SettingsView` 懒挂、`useMemo`、render 期 `setState`、H-064 对比度）+ `ErrorBoundary`/流式 `seq`/`terminal-input-filter`/焦点审批补测 | - | medium | done |
| Session 5 | [T-117](../../specs/T-117-frontend-e2e-test-slimming.md)：前端与 E2E 冗余测试瘦身、Vitest 提速、关闭 `H-064` 守卫与本计划归档收口 | Session 4 | medium | done |
| Session 6 | [T-115](../../specs/T-115-harness-guards-and-archive.md)：Harness 门禁漏洞修补（`guard.py`/`policy.json`/`test_integrity.py`/`ci_scope.py`）+ Python 自测提速 + 归档 `T-093`～`T-114` | - | harness | done |

## 决策日志

- 2026-12-12（人类确认）：按 6 会话顺序执行，首会话启动 `T-100`；`stream_redact.rs` 与 `src/lib/ui/{button,collapse,text-field}.test.tsx` 采用保留薄接线或合并用例策略，不整文件删除、不新增 `test-waivers.json`；`T-093`～`T-099` 归档与 Harness 治理在 Session 6 统一收口。
- 2026-12-12：巨型但已很快的 Rust 测试文件拆分（`react_loop.rs` 0.66s、`storage_sqlite.rs` 0.24s）暂不挤占核心 6 会话，视需要单开可选维护 PR。

## 进展

- 2026-12-12：完成全仓 4 套测试耗时测量与审计，建立本执行计划及 `T-100`、`T-101` 规格；完成 Session 1（`T-100`，PR #200）。
- 2026-12-12：完成 Session 2（`T-101`）：消除 Windows Job Object 正常退出/Drop 冗余同步 `taskkill`、补齐 MSIX/WindowsApps 脱离兜底、PTY 流通道有界化与 `pty_ops` 事件驱动去轮询，将全工作区热构建 `cargo test --workspace` 从 `39.49s` 压降至 `14.78s`（828 用例全过）。
- 2026-12-12：完成 Session 3（`T-105`）：收敛三协议公共 HTTP/`list_models` 测试至 `provider-common`、合并 `http_mock` 夹具、抽离共享 `test-rust-lexer` 并清理 `stream_redact` 与审批策略重复矩阵，同时补齐 `acl`（`H-058`）、`keychain` 与 `storage-sqlite`（并修复并发冷启动切 WAL 触发 `SQLITE_BUSY` 竞态）高风险盲区；全工作区 `cargo test --workspace` 805 用例全过。
- 2026-12-12：完成 Session 6（`T-115`）：封堵 `guard.py`/`policy.json` 子 shell 引号绕过与 `merge-lock`/`command_rules` 盲区，修复 `test_integrity.py` 跨行跳过检测与多级嵌套 Rust 测试路径识别/聚合盲区，补齐 `ci_scope.py` 跨域路径映射；清空 `harness/test-waivers.json` 历史豁免，归档 `T-093`～`T-114` 至 `archive-M2-core.md` 并移入两份已完成执行计划至 `completed/`；通过 `core.py` 只读 `.git` 快路径、`rust_lines.py` 正则剥离与测试轻量模板仓库/只读子进程并发，将 `harness/tests`（增至 130 用例）在 Windows 下由 `32.1s`（含 43.5s 峰值）压降至 `8.2s`（wall `8.5s`）。
- 2026-12-12：完成 Session 4（`T-116`）：优化 `ChatMessageList`/`MarkdownContent`/`StepTimeline`/`StepGroup`/`CompactionDivider` 流式渲染隔离与 `ChatWorkspace` 稳定切片，`SettingsView` 4 Tab 按需懒挂并 `hidden` 保活，消除 `ContextStatusPopover` render 期同步 `setState`，修复 `ModelSwitcher` `H-064` 对比度并同步更新设计文档；新增顶层 `ErrorBoundary`、`terminal-input-filter` 跨 chunk 单测、流式 `seq` 单调水位线去重/乱序防线及多待审批卡动态焦点回归。
- 2026-12-12：完成 Session 5（`T-117`）并收口全部 6 会话：去除 `arch-guard.test.ts` 与 `design-guard.test.ts` 中与 `bun run lint` 重复的全仓 ESLint `lintFiles` 扫描，并以 `src/test/src-fs.ts`（`ts.sys`）替代 `design-guard`/`frontend-hygiene`/`layering` 三处 650+ 虚拟 `?raw` 模块展开；在 `vite.config.ts` 将 `setup.ts` 仅挂载于 `ui` 项目、测试态跳过 `@tailwindcss/vite`、`node-guards` 改用 `threads`、前端单测统一 `userEvent.setup({ delay: null })` 并拆解超百行多幕剧/改写锁类名脆断言；按单一归属层原则收敛 4 份 E2E 冗余用例（默认 47→42 条、全双模式 58→50 条，全量 Playwright 42/42 通过，10 项暗色视觉锚点与 `e2e-guards` 6/6 保持全绿）；关闭 `H-064` 对比度守卫（`bg-surface-subtle` 纳入 `DARK_ACCENT_SOFT_SURFACES`，全仓 `bun run lint` 零违规）；全量 `bun run test`（111 文件 / 1,477 用例，零删文件、零 `test-waivers.json`）由改造前冷态 `24.55s`（热态 wall `22.27s`）压降至连续两次热态 `5.31s`/`5.23s`（wall `5.86s`/`5.75s`），达成 `<= 10s` 目标。至此全部 6 会话目标（Rust `40.64s -> 14.78s`、Vitest `22.27s -> 5.75s`、Harness Python `32.1s -> 8.2s`、P0 安全补洞与高风险补盲）全部达成并归档。
