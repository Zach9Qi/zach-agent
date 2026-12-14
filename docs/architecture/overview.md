---
status: active
updated: 2026-12-14
---

# 架构总览

> 工程骨架与技术选型见 [ADR-0002](adr/0002-tech-stack-and-workspace.md)，分层守卫见 [ADR-0003](adr/0003-layering-enforcement.md)，无头运行时抽离与前端共享/开发隔离层见 [ADR-0024](adr/0024-headless-agent-runtime-and-turn-outcomes.md)，独立上下文管理与检查点压缩见 [ADR-0025](adr/0025-context-management-and-compaction.md)，三栏工作台、可扩展右侧面板与真 PTY 内置终端见 [ADR-0026](adr/0026-three-column-workbench-and-pty-terminal.md)，运行时子 crate 拆分与无环边界见 [ADR-0029](adr/0029-runtime-crate-split-frontend-state-and-ts-codegen.md)。

## 技术栈基线
- **桌面壳与后端**：Tauri 2 + Rust（Cargo Workspace 多 crate 组织）
- **前端构建与运行时**：React + TypeScript + Vite，包管理与脚本运行时统一使用 **Bun**（同时作为 M2 用户级 TypeScript 插件宿主运行时）
- **样式与 UI 组件体系**：**Tailwind CSS**（语义化 CSS 变量承载 Apple 亮/暗双色灰阶、圆角、阴影与毛玻璃 token）+ **源码级无头 UI 原语（`src/lib/ui/` 自研实现）** + `unplugin-icons` 构建期内联 Iconify 图标（`@iconify-json/lucide` 常规线性图标与品牌 logo 集）
- **测试体系**：前端单测用 Vitest（`bun run test`），Rust 端用 `cargo test --workspace`，CI 端到端冒烟用 Playwright（`bun run test:e2e`），平时视觉与交互验收优先用 Claude / Antigravity 内置浏览器

### 为什么选择源码级无头 UI 原语（`src/lib/ui/`）+ Tailwind CSS
1. **贴合苹果官网设计语言**：不携带 Ant Design / MUI 等后台组件库的固有视觉烙印，100% 由项目语义化 token 控制留白、中性灰阶、无边框微阴影层次与毛玻璃质感，同时获得受控的键盘导航、焦点陷阱与 ARIA 无障碍能力。
2. **契合定制化内联时间轴**：核心交互（汇总胶囊原位展开结构化步骤时间轴、流内权限审批卡、声明式插件配置表单）基于 `Collapse`、`Dialog`、`Select`、`SegmentedControl` 等源码级原语配合 CSS 过渡即可直接拼装，无需对抗黑盒组件样式覆盖。
3. **契合分层门禁与 AI 维护**：基础组件源码直接位于仓库 `src/lib/ui/` 内，零第三方 UI 原语运行时包依赖，类型透明且严格受前端单向依赖 lint 约束。

## 目录与 Workspace 约定
| 路径 | 职责 |
|---|---|
| `crates/agent-core/` | **独立微内核 crate**：仅包含可中断单 Agent ReAct 循环、生命周期事件分发、模型标识/路径前缀纯原语（`MAX_MODEL_ID_CHARS` / `DEFAULT_API_PATH_PREFIX` / `normalize_model_id`）与插件 Trait SPI（`Storage` / `Context` / `Retriever` / `Tool` / `Hook` / `ModelProvider`），**严禁依赖 `tauri`**，支持后续独立编译为无头服务或 CLI |
| `crates/runtime-dto/` | **纯跨端 IPC DTO 与脱敏错误底座 crate**：承接全部跨端传输结构体/枚举、`IpcError` 与事件脱敏投影，默认生产依赖仅限 `agent-core`、`security-redact`、`serde`、`serde_json`（仅可选非默认 feature `ts-export` 引入 `ts-rs`，经 `bun run ipc:sync` / `ipc:check` 自动生成 6 份 `src/types/ipc-*.generated.ts` 并在双工具链 CI 强校验零漂移），`#![forbid(unsafe_code)]` 且零网络/异步/工具/策略/终端/存储/桌面壳依赖，见 [ADR-0029](adr/0029-runtime-crate-split-frontend-state-and-ts-codegen.md) |
| `crates/runtime-config/` | **纯同步静态配置与模型目录/计费 crate**：承接 `providers.json` / `settings.json` / `policy.json` 原子持久化与校验、7 项服务商预设注册表与 `ResolvedConnection`、内嵌模型目录快照（`data/model-catalog.generated.json`）与单步微美元计费，`#![forbid(unsafe_code)]` 且零 `provider-*` / 异步 / HTTP / 终端 / 审批引擎 / 工具 / 存储 / 桌面壳依赖，见 [ADR-0029](adr/0029-runtime-crate-split-frontend-state-and-ts-codegen.md) |
| `crates/agent-runtime/` | **无头运行时组合 crate**：复用并重导出 `runtime-dto` 与 `runtime-config`，承接跨 crate `dto_convert`、三协议适配器唯一构造器（`runtime/provider_builders.rs`）、独立可构造的 `TerminalOrchestrator`、会话/Trace 投影、运行期审批与会话信任、工作区与回退编排及 `ChatRuntime`/`StreamSink` 抽象，**严禁依赖 `tauri*`/钥匙串/SQLite**（通过参数注入 `Storage` 与 `CredentialStore`），见 [ADR-0024](adr/0024-headless-agent-runtime-and-turn-outcomes.md) 与 [ADR-0029](adr/0029-runtime-crate-split-frontend-state-and-ts-codegen.md) |
| `crates/security-redact/`、`crates/workspace-sandbox/`、`crates/command-guard/` | 零存储/零策略/零桌面壳依赖的基础安全原语 crate：全仓统一凭据与流式脱敏（`security-redact`）、跨平台工作区路径边界校验与禁用模式匹配（`workspace-sandbox`）、跨平台命令词法切分/高危基线与安全前缀白名单（`command-guard`），见 [ADR-0020](adr/0020-architecture-boundaries-and-primitives-extraction.md) |
| `crates/provider-common/` | 多协议模型适配器共享的传输、退避重试、编码辅助、错误脱敏与 SSE 字节切行基础设施，见 [ADR-0020](adr/0020-architecture-boundaries-and-primitives-extraction.md) |
| `crates/terminal-pty/` | 独立跨平台唯一真 PTY 引擎（`portable-pty` + `vt100` + 一次性 Agent 命令 `run_ephemeral_command` 原子销毁进程树与 ConPTY + 全局人类交互终端 `PtyManager` + 转义白名单与 Rust `CSI 6 n` 代答 + `seq` 原子快照与安全 SGR/纯文本双轨脱敏），`#![forbid(unsafe_code)]` 且零策略/工具/存储/桌面壳依赖，见 [ADR-0026](adr/0026-three-column-workbench-and-pty-terminal.md) |
| `crates/`（其余子包） | 官方底座插件 crate（如 SQLite Schema v8 会话/Trace/回合终态/文件快照/压缩检查点存储、三协议模型适配器、无状态审批策略引擎、4 项文件沙箱与 3 项受控终端工具共 7 项内置受控工具、独立上下文管理与四层递进压缩 `crates/context-manager`） |
| `src-tauri/` | **纯桌面宿主薄壳**：窗口装配与导航、Tauri plugin 初始化、操作系统钥匙串适配、capabilities 最小权限声明（含终端 7 项命令与 `RunEvent::Exit` PTY 清理）、以薄 `#[tauri::command]` 与 `TauriChannelSink` 转发至 `agent-runtime::ChatRuntime` |
| `src/` | React 前端（左中右三栏无边框桌面界面、会话流与带内嵌终端样式的步骤时间轴、按需展开的全局用户 `@xterm/xterm` 终端面板、设置与管理视图） |
| `e2e/` | Playwright 端到端测试 |
| `harness/` | 代理钩子守卫、机械检查（`hx gate` / `hx check`）与子代理定义，见 [ADR-0016](adr/0016-harness-v3.md) |
| `docs/` | 产品、架构、规格与计划的系统记录 |

## 分层规则
违反下列规则会让门禁失败，报错信息写明修复方法；实现细节见 [ADR-0003](adr/0003-layering-enforcement.md)。

- **前端单向依赖**：`types → lib（纯通用工具与 src/lib/ui 无头基础原语，零业务类型依赖）→ shared（跨 feature 业务共享组件与纯元数据） / services → features（含 features/<domain>/state/ 领域状态机与纯转换）→ app（仅保留工作台薄装配壳）`，每层只能依赖左边的层（`shared` 与 `services` 平级互不依赖）；`app` 层禁止直接导入业务 `services`（仅放行窗口壳层 `src/services/window.ts`，即 `services-shell`），业务状态机与 IPC 调用统一归属各 `src/features/<domain>/state/`（见 [ADR-0029](adr/0029-runtime-crate-split-frontend-state-and-ts-codegen.md) 第 2 节）；另设独立 `dev-only`（`src/dev/`）隔离层，仅可依赖 `types`/`lib`/`shared`（禁止依赖 `services`/`features`/`app`），且仅允许 `src/app/App.tsx` 经 `import.meta.env.DEV ? lazy(...) : null` 动态加载且不进生产构建。`services` 是唯一允许 import `@tauri-apps/*`（含动态 `import()`）的层；`features` 之间禁止互相 import（同 `feature` 子目录互引放行）。`src/` 下的文件必须属于上述层之一，入口 `src/main.tsx` 与测试基础设施 `src/test/` 除外。由 `eslint.config.js` 的 `boundaries/*` 规则检查，`src/test/layering.test.ts` 锁住规则本身。
- **Rust 侧单向依赖**：
  - Crate 级：`src-tauri`（桌面薄壳）→ `agent-runtime`（无头运行时）→ `runtime-config`（纯同步静态配置/目录/计费）→ `runtime-dto`（纯跨端契约底座）与官方插件 crates → `agent-core`；安全原语 crates（`security-redact`/`workspace-sandbox`/`command-guard`）零 `agent-core`/DB/HTTP/Tauri 依赖，`runtime-dto` 仅依赖 `agent-core`/`security-redact`/`serde`/`serde_json`（零 `command-guard`/`workspace-sandbox`/`url`/异步/网络/TLS/协议/工具/策略/存储/Tauri），`runtime-config` 仅依赖 `runtime-dto`/`agent-core`/`workspace-sandbox`/`command-guard`/`url`/`serde`/`serde_json`（零 `provider-common`/`provider-*`/异步/网络/TLS/终端/审批/工具/存储/Tauri），`terminal-pty` 零 `approval-policy`/`tool-*`/存储/HTTP/Tauri 依赖，`approval-policy` 零 `tool-*`/`runtime-dto`/`runtime-config` 依赖，`agent-runtime` 生产依赖闭包零 `zach-agent`/`tauri*`/`wry`/`tao`/`keyring`/`storage-sqlite`/`rusqlite`/`libsqlite3-sys`，`agent-core` 零桌面壳/异步运行时/HTTP/TLS/数据库/钥匙串依赖，由 `crates/agent-core/tests/{layering,manifest}.rs` 与 `src-tauri/tests/workspace_layering.rs` 机械检查（详见 [ADR-0007](adr/0007-protocol-agnostic-ir-and-plugin-spi.md)、[ADR-0020](adr/0020-architecture-boundaries-and-primitives-extraction.md)、[ADR-0024](adr/0024-headless-agent-runtime-and-turn-outcomes.md)、[ADR-0026](adr/0026-three-column-workbench-and-pty-terminal.md) 与 [ADR-0029](adr/0029-runtime-crate-split-frontend-state-and-ts-codegen.md)）。
  - `src-tauri` 内部：仅 `lib.rs` 负责组装并注入 `SqliteStorage` 与 `KeychainCredentialStore`，业务模块与 `commands.rs` 禁止直接引用 `storage_sqlite::`；`#[tauri::command]` 只能写在 `src/commands.rs` 或 `src/commands/` 下，`lib.rs` 以私有 `mod commands;` 声明并逐项 `pub use`，由 `src-tauri/tests/layering.rs` 检查。

## 安全基线
- 每个 Tauri command 都在 capability 中显式按最小权限授权，默认拒绝。
- 前端传入的文件路径、URL、终端命令参数必须在 Rust 侧经沙箱与审批策略校验。
- API 密钥只存放在操作系统钥匙串中，不进前端状态持久化、不进日志与 Trace 明文。
- 用户级 TypeScript 插件运行于独立 `ts-plugin-host` 子进程，界面渲染仅接受声明式 Schema，禁止注入任意 HTML/DOM。

## 决策记录
见 [ADR 索引](adr/README.md)。
