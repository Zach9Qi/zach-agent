---
status: done
updated: 2026-12-10
task: T-081
---

# T-081 全仓代码结构与 Harness 体系治理收尾与双模式验收

## 目标

完成 2026-12-10 全仓架构与 Harness 治理计划（Wave 0～Wave 3、PR-01～PR-10）的文档收口、ADR 正式定稿、基线归零核验与全量双模式回归验收，使架构文档、ADR 状态与真实代码基线完全一致。

## 范围

- 做：
  - 同步 [overview.md](../architecture/overview.md) 的目录表与 Rust 分层规则（补齐无头 `crates/agent-runtime/` 与 `src-tauri/` 644 生产行纯桌面薄壳定位，移除已过时的 T-001 `Button` 过渡说明），并同步 [mechanical-guards.md](../quality/mechanical-guards.md) 中 `G-09`/`G-11` 指向 `crates/agent-runtime/src/` 的守卫路径。
  - 将 [ADR-0021](../architecture/adr/0021-config-file-split-and-provider-presets.md) 与 [ADR-0024](../architecture/adr/0024-headless-agent-runtime-and-turn-outcomes.md) 的状态由 `proposed` 转为 `accepted`，并同步 [ADR 索引](../architecture/adr/README.md)。
  - 将 `T-078` 审查记录的 1 项 `gate_gap`（拆分为入口 + 同名子目录时单文件断言净减统计局限）录入 [harness-backlog.md](../exec-plans/harness-backlog.md)（`H-052`）。
  - 更新 [arch-and-harness-remediation.md](../exec-plans/completed/arch-and-harness-remediation.md) 全部 10 批进展并归档至 `docs/exec-plans/completed/`，同步 [exec-plans 索引](../exec-plans/README.md) 与跨文档链接。
  - 核验 `harness/arch-baseline.json` 全字段清零，并执行全量 4 域门禁与 `E2E_ALL_SCHEMES=1` 亮/暗双模式 E2E 验收。
- 不做：
  - 不修改任何前后端生产源码、测试代码或 harness 守卫脚本。
  - 不归档 M1 / 终端 shell / 会话回退等其他独立执行计划。

## 行为规格

- **给定** Wave 0～Wave 3 前 9 个 PR（含 `T-074`～`T-080`）均已合入 `main`，**当** 核对 `harness/arch-baseline.json` 与 `hx check arch` 时，**那么** 所有 7 项基线字典/数组均为空且 `hx check arch` 零报错、零提醒。
- **给定** `ADR-0021`（`T-057`～`T-063`）与 `ADR-0024`（`T-074`～`T-080`）所约定的全部架构契约与机械守卫均已落地并经双平台 CI 验证，**当** 检查 [overview.md](../architecture/overview.md) 与 [ADR 索引](../architecture/adr/README.md) 时，**那么** 两份 ADR 均标为 `accepted`，且 `overview.md` 准确描述 `crates/agent-runtime/`、`src-tauri/` 薄壳及前后端单向分层规则。
- **给定** 全仓最新 `main` 代码，**当** 执行全量 4 域门禁与 `E2E_ALL_SCHEMES=1 bun run test:e2e` 时，**那么** 前端静态/单测/生产构建、亮/暗全双模式 Playwright E2E、Rust 全工作区 fmt/clippy/test、Harness 自测与全量 `slop/docs/arch/tests` 检查全部通过。

## 验收项

| id | 描述 | 检查命令 |
|---|---|---|
| A1 | `harness/arch-baseline.json` 7 项基线全部为空（`{}` / `[]`），`hx check arch`、`hx check docs`、`hx check slop --all`、`hx check tests` 全通过 | `python harness/bin/hx.py check arch`；`python harness/bin/hx.py check docs`；`python harness/bin/hx.py check slop --all`；`python harness/bin/hx.py check tests` |
| A2 | `ADR-0021`、`ADR-0024` 与 ADR 索引状态转为 `accepted`，`overview.md` 同步反映 `agent-runtime` 与 `src-tauri` 薄壳，治理计划归档至 `completed/` 且全仓零死链 | `python harness/bin/hx.py check docs` |
| A3 | 前端单测、lint、typecheck、生产构建（零 `data-design-specimen`）、`test:e2e-guards` 与 `E2E_ALL_SCHEMES=1` 全双模式 E2E 全部通过 | `bun run lint`；`bun run typecheck`；`bun run test`；`bun run test:e2e-guards`；`bunx vite build`；`$env:E2E_ALL_SCHEMES='1'; bun run test:e2e` |
| A4 | Rust 全工作区格式、严格 clippy（含 `too_many_lines` 与生产 `let_underscore_must_use`）、全量单测与集成测试及 Harness 自测全部通过 | `cargo fmt --all -- --check`；`cargo clippy --workspace --all-targets -- -D warnings`；`cargo clippy --workspace --lib --bins -- -D warnings -D clippy::let_underscore_must_use`；`cargo test --workspace`；`python -m unittest discover -s harness/tests -q`；`bun run test:harness`；`python harness/bin/hx.py sync-agents --check` |

## 设计要点

- 涉及 `docs/architecture/adr/` 状态变更，按 [操作手册](../runbooks/README.md) 风险分级规则至少按 `medium` 风险走独立 `reviewer` 审查。
- 移动执行计划至 `docs/exec-plans/completed/` 时同步更新 `docs/exec-plans/README.md` 与 `docs/specs/T-078-rust-integration-tests-split.md` 相对路径，保持全仓零失效链接与零孤立文档。

## 待澄清

- 无。
