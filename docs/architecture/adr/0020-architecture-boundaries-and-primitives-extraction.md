---
status: accepted
updated: 2026-12-06
---

# ADR-0020 全仓架构边界重组、公共原语下沉与模块化拆分契约

## 背景

M1 功能闭环（`T-001`～`T-044`）交付后，纯代码层面的架构审查暴露出四类影响可维护性与 M2（TS 插件 / MCP）扩展性的结构债：

1. **依赖方向倒置**：`crates/storage-sqlite/src/redact.rs`（生产 1587 行）承担全仓脱敏引擎，迫使 `src-tauri/src/{stream_redact,dto,session_projection}.rs` 反向依赖 SQLite 存储插件；`crates/tool-fs` 与 `crates/tool-terminal` 被迫依赖 `crates/approval-policy` 以复用路径沙箱与 glob 匹配；前端 `src/features/chat/trace-steps.ts` 与 `tool-presenters.tsx` 存在双向循环导入。
2. **跨 crate 复制与漂移**：`provider-anthropic`、`provider-openai-chat`、`provider-openai-responses` 各自复制 500–650 行 HTTP 重试、错误映射、密钥擦除与 SSE 切行逻辑，已分化出多字节中文吞字（`provider-anthropic`）、5xx 过宽重试（OpenAI 重试 501/505）、EOF 半截断归类分歧与 SSE 流传输错误未擦除 `active_secret` 等缺陷；全仓并存 5 套脱敏实现与 3 套 `denied_path_patterns` 匹配实现。
3. **内置工具硬编码锁死扩展性**：`approval-policy` 靠 `DEFAULT_PATH_ARG_KEYS` / `DEFAULT_COMMAND_ARG_KEYS` 猜工具入参语义，`src-tauri/src/approval.rs` 与 `policy_config.rs` 硬编码 5 个内置工具名，导致未来无路径参数的插件/MCP 工具无法配置自定义规则或使用会话“始终允许”。
4. **超级模块膨胀**：`approval-policy/src/command.rs`（生产 2420 行）、`src-tauri/src/runtime.rs`（2349 行）、`agent-core/src/runtime.rs`（`execute_turn` 988 行）、`src-tauri/src/dto.rs`（1629 行）、`provider-openai-responses/src/sse.rs`（生产 1448 行）、`src/app/App.tsx`（1486 行，27 `useState` + 15 `useRef` + 28 props 透传）、`ProviderProfilesSection.tsx`（1119 行）、`StepTimeline.tsx`（1031 行）与 `trace-steps.ts`（1030 行）单文件混装多类职责。

## 决策

在**保持现有全部外部功能、SQLite Schema v4、IPC 黄金契约与前端交互行为零回归**的前提下，分批执行以下结构重组：

1. **下沉独立安全原语 crate（`T-045`）**
   - 新增 `crates/security-redact/`：仅依赖 `serde`/`serde_json`，承接统一文本/JSON/URL/PEM/引号脱敏与流式跨行脱敏 `ToolOutputLineRedactor`。全仓脱敏统一收口至此，`storage-sqlite`、`provider-common` 与 `src-tauri` 仅依赖它；删除 `src-tauri/src/dto.rs` 重复的手写二次擦除器，切断 `src-tauri/src/{dto,stream_redact,session_projection}.rs` 对 `storage-sqlite` 的直接引用。
   - 新增 `crates/workspace-sandbox/`：零 `approval-policy`/DB/Tauri 依赖，承接跨平台路径规范化、Windows `\\?\` 处理、`WorkspacePathValidator`、glob `matcher` 与统一的 `denied_path_patterns` 校验。`tool-fs`、`tool-terminal`、`approval-policy` 与 `src-tauri/src/workspace.rs` 均依赖 `workspace-sandbox`，消除 3 套重复校验并彻底切断 `tool-fs` 对 `approval-policy` 的依赖。

2. **抽离 `crates/provider-common/` 并拆解 Responses SSE（`T-046`）**
   - 新增 `crates/provider-common/`：沉淀三协议共享的 `normalize_model_id`、HTTP 客户端与重试退避、`Retry-After`、有界响应体读取、错误映射与统一 `is_retryable_status`（仅 `429 | 500 | 502 | 503 | 504 | 529`）、SSE 字节流切行与统一 `finish_eof` 语义、`EventStream` 任务中止包装，以及基于 `security-redact` 的错误消息与 `active_secret` 擦除。
   - 同步修复三协议行为漂移：Anthropic 多字节中文吞字、Anthropic 空 `base_url` 前置校验、OpenAI 5xx 过宽重试、Anthropic/Chat 建连后传输错误透传 `active_secret`、Anthropic EOF 半截断归类。
   - 将 `provider-openai-responses/src/sse.rs` 拆分为 `sse/{mod,wire,state}.rs`。

3. **声明式 `Tool` 策略元数据与命令分析解耦（`T-047`）**
   - 在 `agent_core::Tool` 新增带默认实现的 `fn policy_metadata(&self) -> ToolPolicyMetadata`（描述路径参数键与读写模式、命令参数键及是否允许会话“始终允许”）。`tool-fs` 与 `tool-terminal` 显式声明元数据，策略层优先按元数据判定，不再靠启发式猜键名也不再需要 `inspect_default_command_keys = false` 补丁。
   - 将 `approval-policy/src/command.rs` 拆为 `command/{mod,lexer,unwrap,baseline}.rs`，并将 `src-tauri/src/approval.rs` 中的 Windows `cmd.exe` 词法防绕过扫描收编进 `approval-policy::command`，消除两套词法器漂移；同步修复 `command.rs` 中 `chmod --reference`、危险目录双表不同步与 `del`/`rd` 重复实现。
   - 将 `tool-terminal` 与 `approval-policy` 解耦（终端安全校验与规则执行统一走 `workspace-sandbox` + `approval-policy` Hook）。

4. **拆分 Rust 与前端巨型模块（`T-048`～`T-050`）**
   - Rust 侧（`T-048`）：拆分 `agent-core/src/runtime.rs` 的 988 行 `execute_turn` 及辅助结构；将 `src-tauri/src/runtime.rs` 按职责拆分为 `runtime/{mod,progress,memory_storage,registry,profile_ops,turn_runner,approval_flow}.rs` 并消除 5 处写盘样板与 `approval_resolve_locks` 泄漏；拆分 `src-tauri/src/dto.rs`；收敛 `context-budget/src/prune.rs` 复用 `estimate.rs` 单一公式。
   - 前端侧（`T-049`～`T-050`）：拆分 `src/types/chat.ts` 隔离纯 DTO 与 UI/导航类型；抽 `step-format.ts` 打断 `trace-steps.ts` ↔ `tool-presenters.tsx` 循环依赖；拆分 `trace-steps.ts`、`StepTimeline.tsx`、`ProviderProfilesSection.tsx`、`SecurityPolicySection.tsx`、`SettingsView.tsx`；抽共享 `use-dismissible-layer.ts` 并消除 4 处 render 期同步 `setState`；将 `src/app/App.tsx` 拆分为 `src/app/hooks/` 领域 hooks 与薄组装壳。

5. **明确不在本次变更范围的契约**
   - 保持 SQLite Schema v4、`Storage` SPI 与前后端 IPC 黄金契约（`src/test/fixtures/session-ipc-golden.json`）不变；去除 `StepTrace::boundary` 哨兵所需的 Schema v5 留待 M2 数据模型演进时独立评估。
   - 保持 `src/features/design-specimen/` 作为 `ADR-0006` 零误报视觉回归基线不变。

## 备选方案与放弃原因

- **备选 A：单 PR 一次性全仓重写**。diff 将超过 10,000 行，突破 `pr_size` 门禁且 `reviewer` 无法做有效静态推演，一旦回归难以定位。改为 6 个可独立验证、逐批合并的小 PR。
- **备选 B：把脱敏与路径沙箱放进 `agent-core`**。会违背 `ADR-0007`（微内核只含 IR、事件、循环与 SPI，不引入平台文件/路径实现），且把 1500+ 行脱敏规则耦进微内核。改为独立的轻量基础 crate。
- **备选 C：引入第三方状态管理库（Zustand/Redux）重写 `App.tsx`**。无必要新增依赖，且现有单向分层允许在 `src/app/hooks/` 组织领域 hooks，直接收敛 `App.tsx` 且零新增外部依赖。

## 后果（好的和坏的）

- **好的**：消除 3 处依赖方向倒置、5 套重复脱敏、3 套重复路径校验与 3 份重复 Provider 传输层；提前修复 4 处已定位行为漂移 Bug；为 M2 插件/MCP 工具解除策略硬编码限制；高频改动文件体量与耦合显著下降。
- **坏的**：Workspace 新增 3 个内部 crate（`security-redact`、`workspace-sandbox`、`provider-common`），初次全量编译单元略增；重构需按依赖顺序串行合并 6 个 PR。

## 如何机械地守住这个决策

完整可程序化约束规范见 [mechanical-guards.md](../../quality/mechanical-guards.md)，核心防线如下：
1. Workspace 结构测试锁定：`security-redact` 零 DB/HTTP/Tauri、`workspace-sandbox` 零 `approval-policy`/DB/Tauri、`tool-fs`/`tool-terminal` 零 `approval-policy`、`src-tauri` 业务文件不直引 `storage_sqlite::redact*`。
2. 结构测试锁定全仓仅 `security-redact` 定义脱敏扫描器、仅 `workspace-sandbox` 定义路径归一化与 `denied_path_patterns` 匹配、仅 `provider-common` 定义 HTTP 重试与 SSE 切行原语。
3. 前端测试与 ESLint 锁定：零模块循环依赖、禁止渲染体同步 `setState`、生产文件行数/函数复杂度与组件状态上限棘轮。
