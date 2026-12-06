---
status: accepted
updated: 2026-12-06
---

# ADR-0020 全仓架构边界重组、公共原语下沉与模块化拆分契约

## 背景

M1 功能闭环（`T-001`～`T-044`）交付后，纯代码层面的架构审查暴露出四类影响可维护性与 M2（TS 插件 / MCP）扩展性的结构债：

1. **依赖方向倒置**：`crates/storage-sqlite/src/redact.rs`（生产 1587 行）承担全仓脱敏引擎，迫使 `src-tauri/src/{stream_redact,dto,session_projection}.rs` 反向依赖 SQLite 存储插件；`crates/tool-fs` 与 `crates/tool-terminal` 的生产代码被迫依赖 `crates/approval-policy` 以复用路径沙箱、glob 匹配与命令高危基线分析；前端 `src/features/chat/trace-steps.ts` 与 `tool-presenters.tsx` 存在双向循环导入。
2. **跨 crate 复制与漂移**：`provider-anthropic`、`provider-openai-chat`、`provider-openai-responses` 各自复制 500–650 行 HTTP 重试、错误映射、密钥擦除与 SSE 切行逻辑，已分化出多字节中文吞字（`provider-anthropic`）、5xx 过宽重试（OpenAI 重试 `501`/`505`）、EOF 半截断归类分歧与 SSE 流传输错误未擦除 `active_secret` 等缺陷；全仓并存 5 套脱敏实现与 3 套 `denied_path_patterns` 匹配实现。
3. **内置工具硬编码锁死扩展性**：`approval-policy` 靠 `DEFAULT_PATH_ARG_KEYS` / `DEFAULT_COMMAND_ARG_KEYS` 猜工具入参语义，`src-tauri/src/approval.rs` 靠 `inspect_default_command_keys = false` 补丁并在运行期硬编码二分内置工具名，导致未来无路径参数的插件/MCP 工具无法使用会话“始终允许”且易受参数名碰撞影响。
4. **超级模块膨胀**：`approval-policy/src/command.rs`（生产 2420 行）、`src-tauri/src/runtime.rs`（2349 行）、`agent-core/src/runtime.rs`（`execute_turn` 988 行）、`src-tauri/src/dto.rs`（1629 行）、`provider-openai-responses/src/sse.rs`（生产 1448 行）、`src/app/App.tsx`（1486 行，27 `useState` + 15 `useRef` + 28 props 透传）、`ProviderProfilesSection.tsx`（1119 行）、`StepTimeline.tsx`（1031 行）与 `trace-steps.ts`（1030 行）单文件混装多类职责。

## 决策

在**保持现有全部外部功能、SQLite Schema v4、IPC 黄金契约、ADR-0012 执行期纵深防御、ADR-0013 持久化策略校验与前端交互行为零回归**的前提下，分批执行以下结构重组：

1. **下沉独立脱敏与路径沙箱原语 crate（`T-045`）**
   - 新增 `crates/security-redact/`（仅依赖 `serde`/`serde_json`，零 `agent-core`/DB/Tauri 依赖）：承接统一文本/JSON/URL/PEM/引号脱敏（含内嵌 `.` 的 `sk-` 令牌识别且不吞句末句号）与泛型流式跨行脱敏状态机 `ToolOutputLineRedactor<K>`。`storage-sqlite` 仅保留面向 `agent-core` 结构的薄字段遍历适配；`src-tauri/src/{dto,stream_redact,session_projection}.rs` 统一切换至 `security-redact` 并删除 `dto.rs` 中 255 行手写二次擦除器，切断 `src-tauri` 业务文件对 `storage-sqlite` 的直接引用。
   - 新增 `crates/workspace-sandbox/`（零 `agent-core`/`approval-policy`/DB/Tauri 依赖）：承接跨平台路径规范化、Windows `\\?\` 剥离、`WorkspacePathValidator`、glob `matcher`、统一 `denied_path_patterns` 校验器与 `strip_display_path`，统一纯空白归入 `PathViolation::EmptyPath`、控制字符归入 `PathViolation::ControlChar`（`is_hard_deny() == true`）。`approval-policy`、`tool-fs`、`tool-terminal`、`src-tauri/src/workspace.rs` 均依赖 `workspace-sandbox`，`tool-fs` 生产 `[dependencies]` 移除 `approval-policy`（仅 `[dev-dependencies]` 保留供既有联合集成测试，确保零断言删减）。

2. **抽离 `crates/provider-common/` 并拆解 Responses SSE（`T-046`）**
   - 新增 `crates/provider-common/`（依赖 `agent-core`、`security-redact`、`reqwest`、`tokio`、`bytes`、`futures-core`、`serde`、`serde_json`）：沉淀 `MAX_MODEL_ID_CHARS`、`normalize_model_id`、HTTP 客户端与重试退避、`Retry-After`、有界响应体读取、兼容字符串/数值 `code` 回退 `type` 的 `HttpErrorEnvelope`、统一 `is_retryable_status`（仅 `429 | 500 | 502 | 503 | 504 | 529`）、`SseLineFramer` 切行与统一 `finish_eof`、`ChannelEventStream`（显式透传 `active_secret`，覆盖 Anthropic `x-api-key`/`Authorization` 与 OpenAI `Authorization`）。`src-tauri` 依赖 `provider-common` 复用 `MAX_MODEL_ID_CHARS`。
   - 同步修复三协议行为漂移：Anthropic 多字节中文吞字、Anthropic 空 `base_url` 前置校验、OpenAI `501`/`505` 过宽重试、Anthropic/Chat 流式传输错误密钥擦除、Anthropic EOF 半截断归类。
   - 将 `provider-openai-responses/src/sse.rs` 拆分为 `sse/{mod,wire,state}.rs`。

3. **抽离 `crates/command-guard/` 并新增声明式 `Tool` 策略元数据（`T-047`）**
   - 新增 `crates/command-guard/`（零 `agent-core`/`approval-policy`/DB/Tauri 依赖）：将 `approval-policy/src/command.rs` 拆分为 `command-guard/src/{lib,lexer,unwrap,baseline,whitelist}.rs`，收编 `src-tauri/src/approval.rs` 中的跨平台 `has_unquoted_redirection_or_wildcard_for` 与 `SafeCommandPrefix` 分类，修复 `chmod`/`chown --reference` 跳参漏洞、统一危险目录表与 `del`/`rd` 重复。`tool-terminal` 依赖 `command-guard` 完整保留 `ADR-0012` 第 2 节执行期高危纵深防御，生产 `[dependencies]` 移除 `approval-policy`（仅 `[dev-dependencies]` 保留供既有联合集成测试）。
   - 在 `agent_core::spi` 为 `Tool` 新增带默认实现的 `fn policy_metadata(&self) -> ToolPolicyMetadata`：默认 `ToolPolicyMetadata::default()` 标记 `declared = false`（fail-closed：回退 `DEFAULT_*_ARG_KEYS` 并禁用会话始终允许 `SessionAlwaysScope::Disabled`）；显式声明的工具使用 `ToolPolicyMetadata::declared(...)` / `ToolPolicyMetadata::pure(scope)` 关闭猜键并声明路径/命令/会话始终允许作用域。`approval-policy` 与 `src-tauri/src/approval.rs` 运行期决策与会话豁免完全由元数据驱动，移除 `inspect_default_command_keys = false` 补丁与运行期硬编码工具名分支。
   - 保持 `ADR-0013` §3 第 4 条的 `src-tauri/src/policy_config.rs` 既有受控工具校验不变（M2 引入插件注册表后再基于已注册工具白名单扩展）。

4. **拆分 Rust 与前端巨型模块（`T-048`～`T-050`）**
   - Rust 侧（`T-048`）：拆分 `agent-core/src/runtime.rs` 的 988 行 `execute_turn` 与辅助结构；将 `src-tauri/src/runtime.rs` 拆分为 `runtime/{mod,progress,memory_storage,registry,profile_ops,turn_runner,approval_flow}.rs`，消除 5 处写盘样板与 `approval_resolve_locks` 泄漏；拆分 `src-tauri/src/dto.rs`；收敛 `context-budget/src/prune.rs` 复用 `estimate.rs` 单一估算公式。
   - 前端侧（`T-049`～`T-050`）：拆分 `src/types/chat.ts` 隔离纯 IPC DTO 与 UI/导航类型；抽 `step-format.ts` 打断 `trace-steps.ts` ↔ `tool-presenters.tsx` 循环依赖；拆分 `trace-steps.ts`、`StepTimeline.tsx`、`ProviderProfilesSection.tsx`、`SecurityPolicySection.tsx`、`SettingsView.tsx`；抽共享 `use-dismissible-layer.ts`；将 `src/app/App.tsx` 拆分为 `src/app/hooks/` 领域 hooks 与薄壳。

5. **明确不在本次变更范围的契约**
   - 保持 SQLite Schema v4、`Storage` SPI 与前后端 IPC 黄金契约（`src/test/fixtures/session-ipc-golden.json`）不变；去除 `StepTrace::boundary` 哨兵所需的 Schema v5 留待 M2 数据模型演进评估。
   - 保持 `src/features/design-specimen/` 作为 `ADR-0006` 零误报视觉回归基线不变。

## 备选方案与放弃原因

- **备选 A：单 PR 一次性全仓重写**。diff 超 10,000 行，突破 `pr_size` 门禁且 `reviewer` 无法有效推演。改为 6 个可独立验证、逐批合并的小 PR。
- **备选 B：将脱敏、路径沙箱或命令分析塞进 `agent-core`**。违背 `ADR-0007`（微内核只含 IR、事件、循环与 SPI）。改为 3 个零运行时/零 DB 的基础 crate（`security-redact`、`workspace-sandbox`、`command-guard`）。
- **备选 C：去掉 `TerminalTool::execute` 内置高危命令校验只留 Hook**。会削弱 `ADR-0012` 第 2 节无 Hook 纵深防御并破坏既有安全测试。改为抽离 `command-guard` 供 `tool-terminal` 与 `approval-policy` 共同依赖。

## 后果（好的和坏的）

- **好的**：消除 3 处依赖倒置、5 套重复脱敏、3 套重复路径校验、2 套命令词法器与 3 份重复 Provider 传输层；修复 6 处已定位行为漂移/安全边界缺陷；为 M2 插件/MCP 工具建立 fail-closed 的声明式策略元数据 SPI；高频改动文件体量显著下降。
- **坏的**：Workspace 新增 4 个内部基础 crate（`security-redact`、`workspace-sandbox`、`provider-common`、`command-guard`）；重构需按依赖顺序串行合并 6 个 PR。

## 如何机械地守住这个决策

完整可程序化约束规范见 [mechanical-guards.md](../../quality/mechanical-guards.md)，所有结构测试均按 `ADR-0003` 先用违规样例证明拦得住、再断言真仓干净：
1. Workspace 依赖矩阵（解析 `Cargo.toml` `[dependencies]` 与 `[target.*.dependencies]` 生产闭包，排除 `[dev-dependencies]`/`[build-dependencies]`）+ 去注释源码扫描锁定：`security-redact`/`workspace-sandbox`/`command-guard` 零上层与 IO/DB 依赖、`tool-fs`/`tool-terminal` 生产依赖零 `approval-policy`、`src-tauri` 业务文件不直引 `storage_sqlite::`。
2. 结构测试锁定仅 `security-redact` 定义字符扫描脱敏器、仅 `workspace-sandbox` 定义路径归一化与禁用模式匹配、仅 `provider-common` 定义公共 HTTP/SSE 原语、仅 `command-guard` 定义命令词法分析；审批运行期作用域禁止硬编码内置工具名常量与字面量。
3. 前端 `layering.test.ts` 锁死零模块循环依赖，配套 `hx check arch` / `clippy.toml` / `arch-guard.js` 锁住体量与反补丁棘轮。
