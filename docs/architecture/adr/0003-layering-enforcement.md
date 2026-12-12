---
status: accepted
updated: 2026-12-12
---

# ADR-0003 分层规则的机械检查方式

> 本决策经 [ADR-0024](0024-headless-agent-runtime-and-turn-outcomes.md) 第 3 节（新增 `shared` 与 `dev-only` 层）与 [ADR-0029](0029-runtime-crate-split-frontend-state-and-ts-codegen.md) 第 2 节（领域状态机下沉 `features/<domain>/state/`、禁止 `app` 直调业务 `services` 仅放行 `services-shell`）演进，核心机械守卫机制维持生效。

## 背景
[架构总览](../overview.md) 的分层规则在 T-001 时只是文档约定。T-002 要把它变成门禁失败项，并让报错直接写出修复方法，代理不用回头查文档就能改。需要覆盖三类约束：前端 `types → lib → services → features → app` 单向依赖与 features 互不依赖；只有 services 能调用 Tauri IPC；`agent-core` 不依赖桌面壳，`src-tauri` 的 IPC 入口集中在 `commands` 模块。

## 决策
1. **前端用 `eslint-plugin-boundaries` 7.4.5**，配合 `eslint-import-resolver-typescript` 4.4.5 解析 `@/` 别名，配置写在 `eslint.config.js`，由 `bun run lint`（fe-lint 门禁）执行。规则覆盖 `src/` 下全部脚本扩展名（ts/tsx/mts/cts/js/jsx/mjs/cjs），只写 ts/tsx 时其他扩展名的文件会整个绕过检查。
   - `boundaries/dependencies` 采用 `default: "disallow"`，每层写 allow 策略，再为常见违规写带修复方法的 disallow 策略；未覆盖的组合落到默认信息。按 [ADR-0024](0024-headless-agent-runtime-and-turn-outcomes.md) 与 [ADR-0029](0029-runtime-crate-split-frontend-state-and-ts-codegen.md) 演进为 6 层模型：`types → lib → shared / services → features（含 features/<domain>/state/）→ app` + `dev-only`。
   - `boundaries/files` 将 `src/services/window.ts` 标注为 `services-shell`，`app` 策略先禁止导入 `services`（报错指引迁入 `src/features/<domain>/state/`）再显式放行 `services-shell`（后匹配生效），防止单域业务状态机回流至 `src/app/`；`src/app/App.tsx` 标注为 `app-shell` 独占 `dev-only` 动态懒加载。
   - 打开 `checkAllOrigins`，让 `@tauri-apps/*`（含动态 `import()`）也走策略：第三方包整体放行，非 services 层单独禁止 Tauri 包。
   - 入口 `src/main.tsx` 用文件描述符归类（元素只能匹配目录），并单独写带修复方法的 disallow 策略，因为默认信息里的 `from.element` 对它取不到值。
   - `boundaries/no-unknown-files` 拦住不属于任何层的新文件（如 `src/utils/`），否则它们既不受分层约束也能直接调 Tauri。该规则不支持自定义信息，修复方法写在配置注释里。
   - `src/test/layering.test.ts` 用真实配置 lint 违规样例并断言信息内容，规则被误删或写错时测试失败。
2. **Rust 侧用两份结构测试，不引入新依赖**：
   - `crates/agent-core/tests/layering.rs`：从 `Cargo.lock` 计算 agent-core 的传递依赖闭包，禁止出现 `zach-agent`、`tauri*`、`wry`、`tao`；扫描 `src/**/*.rs` 禁止以 `tauri`、`tauri_*`、`wry`、`tao`、`zach_agent_lib` 为根的路径；扫描前去掉行尾注释和字符串内容。根 crate 名取 `env!("CARGO_PKG_NAME")`，Cargo.lock 里找不到它时直接失败，避免闭包为空的假阴性。
   - `src-tauri/tests/layering.rs`：`#[tauri::command]` 只能出现在 `src/commands.rs` 或 `src/commands/`；lib.rs 必须以私有 `mod commands;` 声明，对外只经显式 `pub use`，`pub use commands::*`、`pub use commands;`、`pub use commands::{self, ..}` 等整体导出被拦截。源码先切成 token 再判断，跨行语句、行尾注释、前置属性、`#[::tauri::command]` 与 `cfg_attr` 包裹都能正确识别。
   - 每条检查先对故意违规的样例字符串断言能拦住，再对真实代码断言干净。

## 备选方案与放弃原因
- **dependency-cruiser**：作为独立 CLI 运行，需要新增一个门禁或把它串进 lint 脚本；编辑器内不提示。boundaries 直接是 ESLint 规则，复用现有 fe-lint 门禁与编辑器集成。
- **只用 ESLint 内置 `no-restricted-imports`**：表达不了“除自身外的其他 feature”，相对路径跨 feature 需要穷举；也拦不住动态 `import()`。
- **自写 ESLint 规则**：完全可控，但要自己维护路径解析与别名，收益不抵成本。
- **Rust 侧调用 `cargo metadata`**：能区分依赖种类和平台，但测试里要起子进程、依赖网络状态与 `serde_json`。`Cargo.lock` 是超集，宁可误报不漏报，对“禁止出现”类检查足够。
- **Rust 侧用 `syn` 解析源码**：更精确，但为结构测试引入解析器依赖不划算；当前用去掉注释和字符串后的文本/token 匹配，样例测试覆盖了已知的绕过与误报写法。

## 后果（好的和坏的）
- 好：违规在 `bun run lint` 和 `cargo test --workspace` 里直接失败，报错写明怎么改；新建顶层目录会被拦，迫使先更新架构文档。
- 好：agent-core 经由其他 crate 间接引入 tauri 也能被发现，`manifest.rs` 原有的直接依赖检查保留。
- 坏：`no-unknown-files` 的报错是英文固定文案，没有修复方法，只能靠配置注释补充。
- 坏：Rust 源码扫描只去掉单行内的注释和字符串，跨行字符串、块注释 `/* */` 里出现 `tauri::` 会误报；两个 crate 的结构测试各有一份 `code_only`，集成测试之间无法共享模块，改动时要同步；`Cargo.lock` 不分平台，某个只在其他平台生效的依赖引入 tauri 也会报。两者目前都不存在，出现时再换成 `syn` 或 `cargo metadata`。
- 坏：boundaries 7 对选择器形状校验严格（空选择器、文件选择器用 `categories` 而非 `category`），写错时 ESLint 直接崩溃而不是给出规则报错；改配置后必须跑 `bun run test`。

## 如何机械地守住这个决策
- 前端：`eslint.config.js` 中的 `boundaries/dependencies` 与 `boundaries/no-unknown-files`，由 fe-lint 门禁执行；`src/test/layering.test.ts`（fe-test 门禁）保证规则本身存在且信息正确。
- Rust：`crates/agent-core/tests/layering.rs`、`crates/agent-core/tests/manifest.rs`、`src-tauri/tests/layering.rs`，由 rs-test 门禁执行。
