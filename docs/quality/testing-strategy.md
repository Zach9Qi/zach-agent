---
status: active
updated: 2026-12-13
---

# 测试策略：红白区分级、单一归属层与精简准则

本文档定义 zach-agent 的测试分层、红/白区保护、编写准入与清理规则，配合 [审查标准](review-rubric.md) 与 [操作手册](../runbooks/README.md) 在守住核心质量底线的同时防止测试单向膨胀。

## 一、核心原则：单一归属层与故障模式准入

同一业务规则、算法或边界条件，只在**最贴近源码、运行最便宜**的那一层测一次。上层只验证接线、编排与跨层契约，不复测下层已覆盖的细粒度矩阵。

新增测试须通过**不可替代故障模式**准入：若该代码写错后能被类型检查/lint 拦住、或后果轻微且人工点测易发现，不强写持久测试；仅对高风险安全、数据完整性、死锁/竞态、协议契约或复杂状态机编写持久回归测试。

| 测试层 | 职责（只测这些） | 禁止（不要写在这里） |
|---|---|---|
| 底层纯单测（`crates/*` 单测、前端纯函数 Node 单测） | 算法、状态归并、协议编解码、脱敏/沙箱/审批规则、表单草稿校验与边界错误路径 | 测外部框架胶水、读无关文件扫源码 |
| 宿主集成与契约测（`src-tauri/tests/*`、`crates/runtime-dto`） | 跨 crate 编排、`ts-rs` 跨端契约、能力最小授权（`acl.rs`）、持久化/凭据写锁竞态、核心主链路接线 | 复测底层 crate 已覆盖的 HTTP 重试、SSE 切行、脱敏矩阵，或在宿主二进制里塞静态源码扫描 |
| 前端组件与交互原语单测（Vitest jsdom） | 有复杂状态机的组件/Hook（滚动贴底、焦点与键盘导航、浮层关闭、Markdown XSS 防护），断言可观测行为与无障碍状态 | 断言具体 Tailwind 类名、图标/SVG 节点数、静态文案、原生 props 或薄 `invoke` 透传，或整页 `<App />` 复测 `features/` |
| Playwright E2E（`e2e/*.spec.ts`） | jsdom 无法替代的真实浏览器几何/滚动物理/溢出/剪贴板、关键页面亮/暗视觉回归，及 1~2 条精简核心主链路冒烟 | 常规业务 CRUD、表单校验、Mock 内部竞态，或把组件单测已覆盖的状态机再写一遍纯 Mock E2E |
| 真实 Tauri 窗口 Smoke（`e2e-tauri/*.tauri.test.ts`） | 仅测 Mock/jsdom 无法替代的 3~5 条生产打包链路（`e2e-harness` 编译期隔离，本地按需 `bun run test:e2e:tauri`、CI 仅每日 `schedule`/手动触发） | 把常规 UI 交互、视觉像素回归或表单校验塞进真窗套件 |
| 静态门禁与结构守卫（ESLint、`hx check arch`、Clippy） | 样式 Token 合规、模块依赖方向（`rust_deps.py`）、文件与函数体量棘轮、禁止跳过测试 | 为静态规则或 CI 文本配置编写数百行套娃元测试、手写词法器或锁内部私有函数名 |

## 二、按风险等级分配测试投入

| 风险等级 | 典型改动 | 测试要求 |
|---|---|---|
| `high` | 安全（审批、沙箱、脱敏、凭据）、IPC、持久化 Schema、跨模块 SPI/ADR、核心 ReAct 状态机 | 严格先写失败测试；覆盖关键错误路径与并发边界；核心条件取反或删行必须有测试失败 |
| `medium` | 单模块功能、新 provider 适配、业务 UI 功能页、一般交互 | 核心纯逻辑写底层单测 + 1 条主路径集成/接线测试；一般 UI 展示分支、样式与文案不强求单测 |
| `low` | 人类直接局部指令、默认配置/行为调整、纯 UI 微调、文案、普通文档、局部重构（生产改动 ≤ 150 行且不碰高风险域/ADR/顶层壳层/`design-waiver`） | **不强制新增测试**；保证既有核心测试、类型检查与 lint 全绿即可 |

## 三、UI 验收与 E2E 准入

- 常规 UI 调整、文案与样式微调由 ESLint `design-guard` 与主会话内置浏览器核对 [anti-patterns.md](../design/anti-patterns.md) 第 2 节，**不强制新增 E2E 或样式单测**；PR CI 仅在改动命中布局/滚动/时间轴/样式/顶层壳层或 `e2e/` 时触发 Playwright E2E，每日定时巡检跑全量双模式。
- 仅当改动引入新的顶层页面、改变复杂滚动/定位布局物理，或存在高风险双模式主题回归时，才扩充 `e2e/*.spec.ts`。

## 四、编写约束与反模式

1. **短测 + 共享夹具**：单个测试用例聚焦单一行为，避免 200+ 行串行堆叠的“多幕剧”；HTTP/SSE/Mock/DTO 构造抽入共享夹具，多输入矩阵使用表驱动/参数化用例。`harness/policy.json` 的 `tests.budgets` 对 `src/**/*.test.tsx`（默认 ≤ 450 行，仅极少数核心状态机/竞态测试设棘轮白名单）、`src/app/App*.test.tsx`（≤ 4 个文件、单文件 ≤ 450 行）、`src/test/tauri-mock/**`（≤ 2000 行且硬禁 `*tauri-mock*.test.*`）、`src-tauri/tests/**`（≤ 2953 行）与 `e2e/*.spec.ts`（≤ 6 个文件、单文件 ≤ 720 行、合计 ≤ 2950 行）实施硬上限校验（`hx check tests`）。
2. **测行为，不锁实现**：前端断言用户可见状态、角色与关键交互结果，ESLint `test-guard/no-brittle-selectors` 禁止组件测试新增 CSS 类选择器与非白名单 `data-*` 探针，E2E `test-guard/no-trivial-e2e-css` 禁止 `cursor` 等非物理布局样式断言；后端断言协议与领域不变量，不锁内部私有函数名。
3. **工具跑真仓优先于元测试**：依赖方向、样式规范与复杂度优先由 `tomllib`/ESLint/Clippy 直接校验真实仓库，`test-guard/no-raw-glob-source-scan` 禁止在 `src/test/` 新增 `?raw` 文本正则扫描（样式 Token 校验例外仅限白名单 CSS 文件），`hx check tests` 禁止在 `crates/`（除红区 `agent-core/tests/{manifest,layering}.rs`）新增手工读取 `Cargo.toml` 或扫描 `forbid(unsafe_code)` 的重复测试。

## 五、红/白区分级保护与冗余清理规则

打破全仓“只增不减”棘轮，将强保护聚焦于核心不变量测试，同时守住防作弊底线：

- **全仓统一底线**：严禁在任何测试文件中新增 `.skip` / `.only` / `.todo` / `#[ignore]` 等跳过标记；严禁为了迁就错误实现而放宽核心断言。
- **红区核心测试（`harness/policy.json` 中 `tests.protected_globs`）**：覆盖安全与隔离（`command-guard`、`workspace-sandbox`、`security-redact`、`approval-policy` 引擎与工作区、`agent-runtime/tests/approval_workspace`、`acl.rs`、`keychain.rs`、`MarkdownContent.test.tsx`、`src/services/opener.test.ts`）、数据与核心引擎（`storage-sqlite`、`agent-core`、`context-manager/src/tests/pipeline.rs`、`terminal-pty`）、跨端契约（`runtime-dto`）与真窗 Smoke（`e2e-tauri/`）。删除红区测试文件受 `hx check tests` 硬拦截，须在 [harness/test-waivers.json](../../harness/test-waivers.json) 逐条列明原因并由人类合并；红区断言净减少会触发醒目提醒。
- **白区测试（红区之外的全部普通业务、UI、Mock 集成、E2E、静态守卫自测与 Harness 测试）**：**允许直接删除文件或删减用例，零 `test-waivers.json` 手续**。需求变更、能力下沉、或发现跨层重复、薄包装透传、锁实现细节与高耗时低收益测试时，直接清理即可。
