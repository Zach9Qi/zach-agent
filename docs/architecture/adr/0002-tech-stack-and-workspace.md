---
status: accepted
updated: 2026-12-14
---

# ADR-0002 技术栈、UI 原语方案与微内核 Cargo Workspace

## 背景

T-001 要把仓库从只有 harness 变成能 `bun run tauri dev` 启动的桌面应用骨架，并让 [policy.json](../../../harness/policy.json) 中的前后端门禁（fe-lint、fe-typecheck、fe-test、rs-fmt、rs-clippy、rs-test）真实运行。产品方向（[vision](../../product/vision.md)）要求：Apple 风格无边框界面、Agent 内核能脱离桌面壳独立编译、M2 支持用户级 TypeScript 插件。[架构总览](../overview.md) 已定下方向，本 ADR 记录落地时的具体版本和几处偏离预期的选择。

## 决策

### 1. 版本基线（2026-11-30 安装时的最新稳定版）

| 层 | 选型 | 版本 |
|---|---|---|
| 桌面壳 | Tauri / tauri-build / @tauri-apps/api / @tauri-apps/cli | 2.13.0 / 2.8.0 / 2.13.0 / 2.13.0 |
| Rust 工具链 | rustc / cargo，edition 2024，workspace `rust-version = "1.97"` | 1.97.1 |
| 包管理与脚本 | Bun（`packageManager: bun@1.4.4`，锁文件 `bun.lock`） | 1.4.4 |
| 前端 | React / Vite / @vitejs/plugin-react | 19.3.1 / 8.4.0 / 6.3.0 |
| 样式 | Tailwind CSS（`@tailwindcss/vite` 插件，CSS-first `@theme` 配置） | 4.3.5 |
| UI 原语 | clsx + tailwind-merge（`src/lib/ui/` 自研零 Radix 原语；原 `@radix-ui/react-slot` 已移除） | 2.1.1 / 3.7.1 |
| 类型检查 | TypeScript 7（`@typescript/native`，提供 `tsc`） | 7.0.2 |
| Lint | ESLint flat config + typescript-eslint（strict）+ react-hooks + react-refresh | 10.16.0 / 8.74.0 |
| 单测 | Vitest + jsdom + Testing Library | 5.1.2 / 31.0.1 / 16.3.3 |

### 2. TypeScript 7 与 6 并存

TypeScript 7.0 没有编程 API，typescript-eslint 8.74 在加载时直接报 `typescript-eslint does not support TS 7.0`。按 TypeScript 官方发布说明的并存方案：

- `"typescript": "npm:@typescript/typescript6@^6.0.2"`：给 typescript-eslint 等通过 peer 依赖 `import "typescript"` 的工具提供 6.0 API；
- `"@typescript/native": "npm:typescript@^7.0.2"`：提供 7.0 的 `tsc`，`bun run typecheck` 用它。

typescript-eslint 支持 TS 7.1 的新 API 后（跟踪 typescript-eslint/typescript-eslint#10940），去掉 6.0 别名。

### 3. Cargo Workspace

根 `Cargo.toml` 管理两个成员，构建产物统一在根 `target/`：

- `crates/agent-core`：微内核。依赖表里不允许出现 tauri（含改名和按平台声明的写法）。当前只导出 `core_info()`，后续放 Agent 循环与插件 SPI。
- `src-tauri`（包名 `zach-agent`，库名 `zach_agent_lib`）：桌面壳。`src/commands.rs` 是 IPC 入口层，`lib.rs` 只做组装。Tauri 的 `#[tauri::command]` 放在 crate 根与 `generate_handler!` 同文件时会产生宏名冲突（E0255），命令放进 `commands` 模块同时符合架构总览的分层。
- `[workspace.lints]`：`unsafe_code = "forbid"`，clippy `all` 为 warn（门禁用 `-D warnings` 升级为错误），`dbg_macro`/`todo`/`unimplemented` 为 deny，`unwrap_used` 为 warn；`clippy.toml` 允许测试函数内 unwrap。
- crate 版本各自写在自己的 `Cargo.toml`，不用 `version.workspace`：界面分别展示内核与壳层版本，两者独立演进。`tauri.conf.json` 不声明 `version`，安装包版本回落到 `src-tauri/Cargo.toml`，与界面显示的壳层版本同源。

### 4. 窗口与权限

- 主窗口 `decorations: false`，由前端 `src/features/window-chrome/TitleBar.tsx` 自绘标题栏（`data-tauri-drag-region` 拖动，最小化/最大化/关闭按钮）。
- `build.rs` 用 `AppManifest::commands(&["app_info"])` 登记应用命令，Tauri 因此为每个命令生成 `allow-`/`deny-` 权限，未授权即拒绝。
- `capabilities/default.json` 只授予 `core:window:allow-start-dragging`、`allow-minimize`、`allow-toggle-maximize`、`allow-internal-toggle-maximize`、`allow-close` 和 `allow-app-info`，不引入 `core:default`。`allow-internal-toggle-maximize` 不能省：双击 `data-tauri-drag-region` 时 Tauri 内置脚本调用的是 `internal_toggle_maximize`，与按钮用的 `toggle_maximize` 权限分开。
- CSP 限定 `default-src 'self'`，IPC 走 `ipc:` 与 `http://ipc.localhost`。

### 5. 样式与 UI 原语

- 颜色走语义变量：`src/styles.css` 在 `:root` 与 `prefers-color-scheme: dark` 中定义 Apple 系统灰阶与强调色，`@theme` 把它们映射为 `bg-surface`、`text-fg`、`text-fg-secondary`、`bg-danger-soft` 等类名。组件里不写色值。
- `src/lib/ui/` 放源码级无头基础组件（自研零 Radix 原语，保留 Tailwind + `clsx`/`tailwind-merge` 组合）：首个组件 `Button` 早期曾基于 Radix `Slot` 支持 `asChild`，后续全仓原语收敛为零 Radix 实现且 `Button` 零 `asChild` 调用，已移除 `asChild` 与 `@radix-ui/react-slot`；常规图标亦已统一为构建期内联 `~icons/lucide/*`。其余 UI 依赖在真正用到时再引入，避免装了不用的依赖。

### 6. 前端分层落地

目录与架构总览一致：`src/types` → `src/lib` → `src/services` → `src/features` → `src/app`。`services/app-info.ts` 和 `services/window.ts` 是仅有的调用 `@tauri-apps/api` 的文件；`features/app-info/AppInfoPanel.tsx` 的 `load` 参数可注入，测试不需要 Tauri 运行时。机械检查由 T-002 负责。

## 备选方案与放弃原因

- **只装 TypeScript 6**：能直接用，但类型检查放弃 7.0 的速度，而且 6.x 是最后一个 JS 实现的大版本，迟早要迁。并存方案把迁移成本限制在 package.json 两行。
- **ESLint 换 Biome / oxlint**：不依赖 TS API，但 react-hooks 规则和 typescript-eslint strict 规则集覆盖不完整，`no-explicit-any`、`ban-ts-comment` 还要与 `hx check slop` 对齐，暂不换。
- **Tailwind 3 + `tailwind.config.js`**：4.x 的 `@theme` 直接在 CSS 里声明 token，少一个配置文件，亮暗切换只改 CSS 变量。
- **agent-core 用 workspace 统一版本**：会让内核和壳层永远同版本，界面上的两个版本号失去意义。

## 后果（好的和坏的）

- 好：六个工程门禁全部真实运行；IPC 契约字段名由 `src-tauri/tests/app_info.rs` 锁住，内核零 Tauri 依赖由 `crates/agent-core/tests/manifest.rs` 锁住。
- 好：命令权限默认拒绝，新增命令必须同时改 `build.rs` 与 capability。
- 坏：`node_modules` 里同时有 TS 6 和 7，`npx tsc` 会去 npm 下载同名的无关包，必须用 `bun run typecheck` 或 `./node_modules/.bin/tsc`。
- 坏：Tauri CLI 要求 `tauri` crate 与 `@tauri-apps/api` 的主/次版本一致，否则 `tauri dev` 直接报错退出。cargo 的 MSRV 感知解析会按 `rust-version` 挑旧版本：最初写 `1.85` 时 tauri 停在 2.11.6，与 npm 的 2.13.0 不匹配，因此 `rust-version` 提到 `1.97`，贡献者需要 Rust 1.97 以上。升级 Tauri 时 `src-tauri/Cargo.toml` 与 `package.json` 要一起改。
- 坏：Vite 开发服务器固定监听 `127.0.0.1:1420`（`devUrl` 同步），监听 `localhost` 时在本机只绑定了 IPv6，`tauri dev` 一直等待前端就绪。

## 如何机械地守住这个决策

- `cargo test --workspace`：`crates/agent-core/tests/manifest.rs` 检查内核依赖表无 tauri、元信息与清单一致；`src-tauri/tests/app_info.rs` 检查 IPC 字段名与版本来源；`src-tauri/tests/config_contract.rs` 检查 capability 含拖拽区双击所需权限、`tauri.conf.json` 不覆盖版本。
- `bun run lint`：`no-explicit-any`、`no-console`、`ban-ts-comment`、`consistent-type-imports` 均为 error，`--max-warnings 0`。
- `bun run typecheck`：`strict`、`noUncheckedIndexedAccess`、`exactOptionalPropertyTypes` 开启。
- `cargo clippy --workspace --all-targets -- -D warnings` 配合 `[workspace.lints]`。
- 前端分层与 services 独占 Tauri 调用：T-002 机械化。
