---
status: active
updated: 2026-12-10
---

# 架构总览

> 工程骨架由 T-001 搭建，具体版本号与选型细节见 [ADR-0002](adr/0002-tech-stack-and-workspace.md)。`src/lib/ui/` 目前只有 Radix `Slot` 封装的 `Button`；`lucide-react`、`motion` 与其余 Radix 原语在首次使用的任务中引入。分层规则已由 T-002 机械化，检查方式见 [ADR-0003](adr/0003-layering-enforcement.md)。

## 技术栈基线
- **桌面壳与后端**：Tauri 2 + Rust（Cargo Workspace 多 crate 组织）
- **前端构建与运行时**：React + TypeScript + Vite，包管理与脚本运行时统一使用 **Bun**（同时作为 M2 用户级 TypeScript 插件宿主运行时）
- **样式与 UI 组件体系**：**Tailwind CSS**（语义化 CSS 变量承载 Apple 亮/暗双色灰阶、圆角、阴影与毛玻璃 token）+ **Radix UI 无头原语（shadcn/ui 源码级组件模式）** + `lucide-react` 线性图标 + `motion` 动画库
- **测试体系**：前端单测用 Vitest（`bun run test`），Rust 端用 `cargo test --workspace`，CI 端到端冒烟用 Playwright（`bun run test:e2e`），平时视觉与交互验收优先用 Claude / Antigravity 内置浏览器

### 为什么选择 Radix UI 无头原语（shadcn/ui 模式）+ Tailwind CSS
1. **贴合苹果官网设计语言**：不携带 Ant Design / MUI 等后台组件库的固有视觉烙印，100% 由项目语义化 token 控制留白、中性灰阶、无边框微阴影层次与毛玻璃质感，同时免费获得键盘导航、焦点陷阱与 ARIA 无障碍能力。
2. **契合定制化内联时间轴**：核心交互（汇总胶囊原位展开结构化步骤时间轴、流内权限审批卡、声明式插件配置表单）基于 `Collapsible`、`Tabs`、`Dialog` 原语配合 `motion` 布局动画可直接拼装，无需对抗黑盒组件样式覆盖。
3. **契合分层门禁与 AI 维护**：基础组件源码直接位于仓库 `src/lib/ui/` 内，类型透明且严格受前端单向依赖 lint 约束。

## 目录与 Workspace 约定
| 路径 | 职责 |
|---|---|
| `crates/agent-core/` | **独立微内核 crate**：仅包含可中断单 Agent ReAct 循环、生命周期事件分发与插件 Trait SPI（`Storage` / `Context` / `Retriever` / `Tool` / `Hook` / `ModelProvider`），**严禁依赖 `tauri`**，支持后续独立编译为无头服务或 CLI |
| `crates/security-redact/`、`crates/workspace-sandbox/`、`crates/command-guard/` | 零存储/零策略/零桌面壳依赖的基础安全原语 crate：全仓统一凭据与流式脱敏（`security-redact`）、跨平台工作区路径边界校验与禁用模式匹配（`workspace-sandbox`）、跨平台命令词法切分/高危基线与安全前缀白名单（`command-guard`），见 [ADR-0020](adr/0020-architecture-boundaries-and-primitives-extraction.md) |
| `crates/provider-common/` | 多协议模型适配器共享的传输、退避重试、错误脱敏与 SSE 字节切行基础设施，见 [ADR-0020](adr/0020-architecture-boundaries-and-primitives-extraction.md) |
| `crates/`（其余子包） | 官方底座插件 crate（如 SQLite 会话与 Trace 存储、模型协议适配、审批策略引擎、内置沙箱工具、上下文预算） |
| `src-tauri/` | Tauri 2 桌面宿主壳：窗口配置、系统钥匙串适配、capabilities 最小权限声明、将微内核事件桥接为前端 IPC 命令与事件流 |
| `src/` | React 前端（双栏无边框桌面界面、会话流与内联步骤时间轴、设置与管理视图） |
| `e2e/` | Playwright 端到端测试 |
| `harness/` | 代理钩子守卫、机械检查（`hx gate` / `hx check`）与子代理定义，见 [ADR-0016](adr/0016-harness-v3.md) |
| `docs/` | 产品、架构、规格与计划的系统记录 |

## 分层规则
违反下列规则会让门禁失败，报错信息写明修复方法；实现细节见 [ADR-0003](adr/0003-layering-enforcement.md)。

- **前端单向依赖**：`types → lib（纯通用工具与 src/lib/ui 无头基础原语，零业务类型依赖）→ shared（跨 feature 业务共享组件与纯元数据） / services → features → app`，另设独立 `dev-only`（`src/dev/`）隔离层，只能依赖左边的层（`shared` 与 `services` 平级互不依赖）。`services` 是唯一允许 import `@tauri-apps/*`（含动态 `import()`）的层；`features` 之间禁止互相 import；`dev-only` 仅允许 `src/app/App.tsx` 经 `import.meta.env.DEV ? lazy(...) : null` 动态加载且不进生产构建。`src/` 下的文件必须属于上述层之一，入口 `src/main.tsx` 与测试基础设施 `src/test/` 除外。由 `eslint.config.js` 的 `boundaries/*` 规则检查，`src/test/layering.test.ts` 锁住规则本身。
- **Rust 侧单向依赖**：
  - Crate 级：`src-tauri` → 官方插件 crates → `agent-core`；`agent-core` 零 Tauri 依赖、零具体异步运行时/HTTP/TLS/数据库/钥匙串绑定。传递依赖闭包、依赖清单与源码路径中不得出现桌面壳（`zach-agent`、`tauri*`、`wry`、`tao`）、异步运行时（`tokio*`、`async-std`、`smol`、`async-io`、`mio`）、HTTP/TLS（`reqwest`、`hyper*`、`ureq`、`surf`、`isahc`、`awc`、`h2`、`rustls`、`native-tls`）、数据库（`rusqlite`、`libsqlite3-sys`、`sqlx*`、`diesel*`、`sea-orm*`、`sled`、`rocksdb`）与钥匙串（`keyring`），由 `crates/agent-core/tests/layering.rs` 与 `manifest.rs` 机械检查（详见 [ADR-0007](adr/0007-protocol-agnostic-ir-and-plugin-spi.md)）。
  - `src-tauri` 内部：`commands`（IPC 入口，只做参数校验与 DTO 转换）→ 应用组装层。`#[tauri::command]` 只能写在 `src/commands.rs` 或 `src/commands/` 下，lib.rs 以私有 `mod commands;` 声明并逐项 `pub use`，由 `src-tauri/tests/layering.rs` 检查。

## 安全基线
- 每个 Tauri command 都在 capability 中显式按最小权限授权，默认拒绝。
- 前端传入的文件路径、URL、终端命令参数必须在 Rust 侧经沙箱与审批策略校验。
- API 密钥只存放在操作系统钥匙串中，不进前端状态持久化、不进日志与 Trace 明文。
- 用户级 TypeScript 插件运行于独立 `ts-plugin-host` 子进程，界面渲染仅接受声明式 Schema，禁止注入任意 HTML/DOM。

## 决策记录
见 [ADR 索引](adr/README.md)。
