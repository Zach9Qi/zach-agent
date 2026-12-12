---
status: done
updated: 2026-12-12
task: T-118
---

# T-118 真实 Tauri 窗口端到端冒烟基建与 Windows 先行闭环（D-001）

## 目标

为 zach-agent 建立可重复、零本机环境污染的真实 Tauri 桌面窗口端到端冒烟套件（Windows 先行，架构天然兼容 macOS/Linux），覆盖生产构建前端产物 `dist/`、CSP、真实 WebView2 IPC/Channel 桥接、SQLite 重启恢复、真 PTY 内置终端与无边框窗体控制，销号长期技术债 `D-001`。

## 范围

- 做：
  1. **壳层编译期隔离（`src-tauri/`）**：在 `src-tauri/Cargo.toml` 新增默认关闭的 optional feature `e2e-harness`（启用 `dep:reqwest`、`dep:serde_json`、`dep:tauri-plugin-wdio-webdriver` `2.0.0-next.1`），不修改 `src-tauri/capabilities/default.json`；新增 `#[cfg(feature = "e2e-harness")] mod e2e_harness;` 模块，要求显式提供 `ZACH_AGENT_E2E_DATA_DIR` 隔离根目录（未设置或无效时拒绝启动），将 `config/`、`data/zach-agent.sqlite`、临时文件测试凭据驱动 `credentials.json` 与 WebView2 `webview/` 用户数据目录全部收敛于该隔离目录，并通过 `no_proxy` HTTP 客户端直连本地测试桩；在 `configure_builder` 下按 `TAURI_WEBDRIVER_PORT` 挂载嵌入式 W3C WebDriver 服务（仅监听 `127.0.0.1`）。
  2. **结构与安全守卫（`src-tauri/tests/`）**：更新 `layering.rs` 与 `workspace_layering/dep_closures.rs`，锁住 `e2e_harness.rs` 仅在 `#[cfg(feature = "e2e-harness")]` 编译、默认生产依赖闭包零 `tauri-plugin-wdio-webdriver` / `reqwest` / `serde_json` 激活、`capabilities/default.json` 零放权，以及 `keychain.rs` 零文件 IO 约束；补充 `e2e_harness` 隔离路径与原子测试凭据驱动单测。
  3. **极薄真窗 Smoke 套件（`e2e-tauri/`）**：引入 `webdriverio`（standalone `remote()` 模式）并复用 Vitest（独立 `vitest.tauri-e2e.config.ts`、`tsconfig.tauri-e2e.json`，纳入 `typecheck` 与 `eslint` 校验），通过 `scripts/run-tauri-smoke.ts` 与 `package.json` 脚本（`build:tauri-smoke`、`test:e2e:tauri`）驱动真实嵌入 `dist/` 的 `zach-agent` 二进制，覆盖 4 条不可被 Mock 替代的真链路：
     - 生产 `dist/` 在 `http://tauri.localhost` 与真实 CSP 下冷启动零运行期/CSP 报错，设置“关于”页从真实 `app_info` IPC 读回真实壳层/内核版本，且 `localStorage` 零密钥；
     - 通过真实 UI 配置自定义 Anthropic 服务商指向本地 Mock SSE Server、保存测试 API Key、发消息收到真实流式回复，关闭并重启真实应用进程（复用同一隔离目录）后从真实 SQLite 完整恢复会话与正文；
     - 打开右侧真 PTY 内置终端并输入带唯一标记的回显命令，验证 xterm.js 实际渲染回显，且退出进程时正常回收；
     - 验证真实 Windows 无边框窗体最大化/还原按钮与窗体尺寸变化，以及 `window.open` 不弹出新窗口、应用来源保持在 `tauri.localhost`。
  4. **CI 与文档收口**：在 `.github/workflows/ci.yml` 增加仅于每日 `schedule` 与手动 `workflow_dispatch` 触发的独立 `tauri-smoke`（`windows-latest`）job（含 `--features e2e-harness` 全目标 Clippy、测试与真窗 Smoke，失败上传截图 artifact，日常 PR 自动跳过且不修改 `verify` 聚合检查契约）；在 `harness/bin/ci_scope.py` 与对应 Python 单测中显式分类 `e2e-tauri/` 与新配置文件避免误触全量；将 `e2e-tauri/**/*.test.ts` 纳入条件测试注册 AST 守卫；更新 `docs/quality/testing-strategy.md`、`docs/quality/scorecard.md` 并在 `docs/exec-plans/tech-debt.md` 销号 `D-001`。
- 不做：
  - 不替代现有 Playwright 42 条几何、滚动物理与亮/暗双模式视觉回归套件（`e2e/*.spec.ts` 保持原职责不变）。
  - 不在常规 PR CI 中默认执行真窗编译与启动，避免拖慢日常迭代。
  - 不修改生产 `capabilities/default.json`、不给生产构建注入任何测试分支或回落文件凭据。
  - 不在本任务中开启 macOS/Linux CI runner 的真窗运行（保持架构跨平台兼容，先在 Windows 跑通闭环）。

## 行为规格

- **给定** 默认生产或常规测试构建（未开启 `e2e-harness` feature），**当** 编译 `zach-agent` 或运行 `cargo test --workspace` 时，**那么** `tauri-plugin-wdio-webdriver` 不参与编译，应用行为、权限集合与依赖闭包与改动前完全一致。
- **给定** 开启 `e2e-harness` feature 构建的测试二进制，**当** 未设置 `ZACH_AGENT_E2E_DATA_DIR` 或传入相对/空白路径启动时，**那么** 进程在初始化阶段立即失败退出，绝不回落访问系统真实 `app_config_dir`、`app_data_dir` 或系统钥匙串。
- **给定** 合法临时目录 `ZACH_AGENT_E2E_DATA_DIR` 与回环端口 `TAURI_WEBDRIVER_PORT`，**当** 启动嵌入真实 `dist/` 的 `zach-agent` 二进制时，**那么** 窗口正常展示、WebDriver 仅监听 `127.0.0.1:<port>`、全部配置/SQLite/测试凭据/WebView2 数据均落盘于该临时目录，且关闭并重启同一临时目录后已保存的 Provider 配置、API Key 与 SQLite 会话历史可完整恢复。
- **给定** 本机执行 `bun run test:e2e:tauri` 或 GitHub Actions 触发 `schedule`/`workflow_dispatch`，**那么** 4 条真实窗口 Smoke 全部通过，失败时向 `test-results/tauri-smoke/` 落盘截图，结束时自动清理临时目录并终止应用与本地桩进程。

## 验收项

| id | 描述 | 检查命令 |
|---|---|---|
| A1 | 默认生产构建与依赖闭包零 `e2e-harness`/`tauri-plugin-wdio-webdriver` 污染，`capabilities/default.json` 零修改 | `cargo test --workspace` |
| A2 | `e2e-harness` 隔离路径校验、原子测试凭据驱动单测与 Clippy 均全绿 | `cargo test -p zach-agent --features e2e-harness` 与 `cargo clippy -p zach-agent --all-targets --features e2e-harness -- -D warnings` |
| A3 | 真实 Windows 窗口 4 条 Smoke（冷启动/CSP/真 IPC、发消息与 SQLite 重启恢复、真 PTY 终端回显、无边框窗体控制与导航拦截）全部通过 | `bun run test:e2e:tauri` |
| A4 | `e2e-tauri/` 与新配置纳入严格 TS/ESLint/CI scope 检查且零回归 | `bun run typecheck`、`bun run lint` 与 `python -m unittest discover -s harness/tests -q` |
| A5 | 全仓门禁全绿，且 `tech-debt.md` 已销号 `D-001` | `python harness/bin/hx.py gate` |

## 设计要点

- **驱动选型**：采用 `tauri-plugin-wdio-webdriver` `2.0.0-next.1`（对齐 `tauri 2.13` / `gtk 0.19`、`COMMANDS = &[]` 零前端 IPC 权限）+ `webdriverio` standalone `remote()` + Vitest，规避 WebView2 v150+ 在 GitHub Actions `windows-latest` 管理员进程下屏蔽 `--remote-debugging-port` 导致传统 `tauri-driver` + `msedgedriver` 超时的上游阻断，且免维护 `msedgedriver` 版本对齐并天然兼容 macOS/Linux。
- **前端真实产物嵌入**：通过 `bun run build` 生成 `dist/`，再以 `cargo build --manifest-path src-tauri/Cargo.toml --features tauri/custom-protocol,e2e-harness` 产出直接加载 `http://tauri.localhost` 嵌入资源的二进制，验证生产态资源打包与 CSP 策略，同时复用 `target/debug` 增量缓存避免 `--release` 全量 LTO 耗时。
- **凭据隔离边界**：`src-tauri/src/keychain.rs` 保持只连系统钥匙串与零文件 IO 守卫不变；测试专用文件凭据驱动仅存在于 `#[cfg(feature = "e2e-harness")]` 的 `src-tauri/src/e2e_harness.rs`，复用既有 `KeychainDriver` trait 注入 `KeychainCredentialStore::with_driver`。

## 待澄清

无。
