---
status: doing
updated: 2026-12-12
task: T-106
---

# T-106 Harness 体量门禁收紧、`src/styles.css` 模块拆分与 `ci_scope`/`scripts` 补盲

## 目标
补齐体量门禁对 CSS 与前端测试支撑代码的盲区、将超限的 `src/styles.css` 按域拆分为不超过 500 行的样式模块、将 `crates/agent-core/src/` 等跨端契约路径纳入前端单测触发范围，并加固模型目录同步脚本的超时/缺失处理与跨栈预设枚举一致性校验。

## 范围
- 做：
  1. **CSS 体量门禁与样式模块化**：
     - 扩展 `harness/policy.json` 的 `arch.css_globs` 显式覆盖 `src/*.css` 与 `src/styles/*.css`，修改 `harness/bin/lib/arch.py` 使 `check_arch` 的 `max_prod_lines`（500 软告警 / 650 硬上限）同时扫描 `css_globs` 匹配文件；同步保持 `harness/bin/lib/css_guard.py` 对全部 `css_globs` 文件的渐变约束不弱化。
     - 按职责将 `src/styles.css`（689 行）拆分为 `src/styles.css`（保留 `@import "tailwindcss";`、子模块 `@import`、`@theme`、亮/暗语义变量、局部主题预览、全部 `@utility`、动效降级与全局基础样式）+ `src/styles/scrollbar.css` + `src/styles/terminal.css` + `src/styles/syntax.css`，每份均 ≤ 500 行且不在 `harness/arch-baseline.json` 登记 CSS 豁免。
     - 同步更新 `vite.config.ts`、`harness/eslint/design-guard.js`、`src/test/design-tokens.test.ts`、`src/test/design-guard.test.ts` 与 `src/test/frontend-hygiene.test.ts`，使 CSS 聚合读取、孤儿变量/死 `@utility`/Token 防覆盖守卫与孤儿样式模块检查覆盖 `src/styles/*.css`。
  2. **`src/test/` 非测试支撑代码体量棘轮**：
     - 从 `harness/policy.json` 的 `arch.exclude` 移除 `src/test/`（仍保留 `*.test.ts`/`*.test.tsx`/`*.spec.ts`/`*.spec.tsx` 豁免），使 `src/test/` 下可运行支撑代码进入 `max_prod_lines` 监控。
     - 在 `harness/arch-baseline.json` 的 `max_prod_lines` 中为当前超限存量 `src/test/tauri-mock-core.ts` 登记精确有效行数 `2368` 作为只降不升的棘轮上限，为后续拆薄留好机械防线。
     - 在 `harness/tests/test_checks.py` 补充单元测试，锁定 CSS 超限拦阻、`src/test/` 支撑代码超限拦阻与 `*.test.ts` 正常豁免。
  3. **`harness/bin/ci_scope.py` 跨端契约与样式目录补盲**：
     - 将 `crates/agent-core/src/`、`crates/agent-runtime/src/provider_presets.rs` 与 `crates/agent-runtime/src/model_catalog.rs` 纳入触发 `frontend` 域（`frontend=True, rust=True, e2e=False`）的跨端契约路径清单。
     - 将 `src/styles/` 纳入 `E2E_SMOKE_PREFIXES` 与 `E2E_CHAT_SCROLL_PREFIXES`，确保子样式文件改动同样触发定向 E2E 提醒与 `frontend`+`e2e` 作用域，并在 `harness/tests/test_ci_scope.py` 补充正反单测锁定。
  4. **`scripts/` 模型目录同步脚本加固与预设枚举对齐校验**：
     - `scripts/model-catalog-sources.ts`：为远端 `fetch` 增加默认 30 秒超时保护（`AbortSignal.timeout`）以及超时、网络失败、HTTP 错误与 JSON 解析失败的中文上下文错误。
     - `scripts/sync-model-catalog.ts`：`--check` 模式读取目标快照前处理文件缺失场景，输出清晰中文指引（提示运行 `bun run catalog:sync`）并返回退出码 `1`，不裸抛 `ENOENT`。
     - `scripts/sync-model-catalog.test.ts`：补充跨栈预设枚举对齐测试，校验 `PRESET_TO_MODELS_DEV`、`CANONICAL_PROVIDER_PRIORITY` 与 `crates/agent-runtime/src/provider_presets.rs`、`crates/agent-runtime/src/model_catalog.rs::preset_catalog_key` 一致；补充超时/网络错误与 `--check` 缺失文件单测。
- 不做：
  - 不修改任何 Rust 生产或测试源码（仅只读 Rust 文件用于跨栈对齐校验）。
  - 不拆分 `src/test/tauri-mock-core.ts` 内部实现（本次仅加棘轮锁定上限）。
  - 不删减或放宽任何现有门禁、守卫规则、权限策略或新增 `test-waivers.json` 豁免。

## 行为规格
1. **CSS 体量门禁与样式拆分**：
   - 给定 `src/` 或 `src/styles/` 下超过 650 行的 CSS 文件，当执行 `check_arch` 时，那么必须返回硬错误拦截；给定任意 `src/styles/*.css` 中出现 `gradient(`，当执行 `check_arch` 时，那么必须被 `css_guard` 拦截。
   - 给定拆分后的 `src/styles.css` 及 `src/styles/*.css`，当执行 `bun run build`、前端单测与 `e2e/smoke.spec.ts` 时，那么所有视觉变量、滚动条、终端与语法高亮规则全部完整打包生效，且任意单份 CSS 文件 ≤ 500 行。
2. **测试支撑代码棘轮**：
   - 给定 `src/test/` 下新建超 650 行的非 `*.test.*` / `*.spec.*` 文件，当执行 `check_arch` 时，那么必须报硬错拦截；给定超 650 行的 `*.test.ts`，那么仍正常豁免。
   - 给定 `src/test/tauri-mock-core.ts` 行数保持 ≤ 2368 行，那么 `check_arch` 通过；若反弹超过 2368 行，那么必须报硬错拦截。
3. **`ci_scope` 跨端契约与样式路由**：
   - 给定仅变更 `crates/agent-core/src/*`、`crates/agent-runtime/src/provider_presets.rs` 或 `crates/agent-runtime/src/model_catalog.rs`，当调用 `classify_paths` 时，那么返回 `frontend=True, rust=True, e2e=False, harness=False`；给定仅变更 `crates/agent-core/Cargo.toml` 或 `crates/storage-sqlite/src/lib.rs`，那么仍只触发 `rust=True`。
   - 给定变更 `src/styles/*.css`，当调用 `classify_paths` 与 `recommended_e2e_specs` 时，那么触发 `frontend=True, e2e=True` 并推荐 `e2e/smoke.spec.ts` 与 `e2e/chat-scroll.spec.ts`。
4. **模型目录同步脚本加固与预设对齐**：
   - 给定远端请求超时、网络异常或非 2xx HTTP 响应，当调用 `loadJsonSource` 时，那么抛出含目标 URL 与具体原因的中文错误。
   - 给定 `--check` 指向不存在的输出路径，当调用 `runCli` 时，那么向 `stderr` 输出含 `bun run catalog:sync` 指引的中文信息并返回 `1`。
   - 给定仓库中的 `scripts/model-catalog-schema.ts`、`crates/agent-runtime/src/provider_presets.rs` 与 `crates/agent-runtime/src/model_catalog.rs`，三方内置预设键集合严格一致，且非聚合原生预设的 `models.dev` ID 全部位于 `CANONICAL_PROVIDER_PRIORITY` 中。

## 验收项
| id | 描述 | 检查命令 |
|---|---|---|
| A1 | `harness` Python 单测、体量检查与文档校验全绿 | `python -m unittest discover -s harness/tests -p "test_*.py"` 与 `python harness/bin/hx.py check arch` |
| A2 | 前端 lint、typecheck、Vitest（含设计守卫、卫生守卫与目录同步对齐单测）全绿 | `bun run lint`、`bun run typecheck`、`bun run test` |
| A3 | 完整本地门禁全绿 | `python harness/bin/hx.py gate` |
| A4 | Vite + Tailwind v4 生产构建成功且顶层样式壳层定向 E2E 全绿 | `bun run build` 与 `bunx playwright test e2e/smoke.spec.ts` |

## 设计要点
- `harness/bin/lib/arch.py` 合并 `globs` 与 `css_globs` 统一纳入行数与基线检查，保持 `css_guard.check_css_gradients` 在最后继续执行。
- `src/styles.css` 顶层紧随 `@import "tailwindcss";` 按序引入 `./styles/scrollbar.css`、`./styles/terminal.css`、`./styles/syntax.css`，满足 CSS `@import` 置顶规范并保持 `:root` / `:root[data-theme="dark"]` 留在 `src/styles.css` 以兼容既有 Rust 契约测试 `src-tauri/tests/config_contract.rs`。
- 跨栈预设对齐单测放在 `scripts/sync-model-catalog.test.ts`（归属 `vitest` 的 `node-guards` 项目，不进入生产包），并在 `ci_scope.py` 将 Rust 侧两处声明文件关联至 `frontend` 域以双向闭合。

## 待澄清
无。
