---
status: accepted
updated: 2026-12-14
---

# ADR-0032 统一提示词与技能（Prompt & Skill）体系契约（演进 0007、0008、0010、0025、0028、0029）

## 背景

基于 [统一提示词与技能体系设计方案](../prompt-and-skill-system-design.md) 与对 `origin/main`（`36029fa`）的核验，当前运行时主链在 `turn_runner/prep.rs`、`context_support.rs` 与 `compact_ops.rs` 三处均向模型传 `system: None`，`agent-core` 的 `ModelRequest.system` 仅为单字符串 `Option<String>`，`provider-anthropic` 仅支持单 `WireSystemBlock` 缓存断点且 `provider-openai-responses` 未接 `prompt_cache_key`。同时，通用与研发双场景缺少角色预设、用户画像、作用域规则、标准 `SKILL.md` 渐进加载、压缩期活跃技能存活、快捷模板与外部目录一次性信任闭环。首个正式版本前不做旧配置/旧库迁移，按 P1～P3 拆分为 [T-149](../../specs/T-149-system-prompt-ir-provider-cache-and-schema-v14.md)～[T-162](../../specs/T-162-settings-skills-templates-e2e-and-adr0032-closure.md)（14 个正交任务、9 个波次）落地；P4（M2 能力包与条件规则联动）在本文定界，待 M2 `ts-plugin-host` 与 M3 知识库就绪后再立项。

## 决策

1. **三段式 `SystemPrompt` IR、多协议前缀缓存与指纹口径**
   - `crates/agent-core` 新增 `SystemPrompt { static_blocks: Vec<String>, session_blocks: Vec<String>, dynamic_tail: Vec<String>, cache_key: Option<String> }`（提供 `is_empty()`、`flatten_text()`、`from_plain(...)`），将 `ModelRequest`、`TurnRequest`、`ContextInput`、`PreparedContext`、`PostModelContextInput` 与 `CompactionRequest` 的 `system` 字段统一演进为 `Option<SystemPrompt>`。
   - `compute_context_fingerprint` 纳入 `SystemPrompt` 三段文本并带段边界分隔，确保任一段变化即失效旧用量锚点；`cache_key` 仅用于协议缓存路由，不参与正文 token 计数。
   - **三协议映射**：
     - `provider-anthropic`：`static_blocks` 非空合并为 block 0（带 `cache_control: ephemeral`），`session_blocks` 非空合并为 block 1（带 `cache_control: ephemeral`），`dynamic_tail` 非空合并为 block 2（不打 `cache_control`）；顶层仍保留 `cache_control: ephemeral`，单请求断点总数恒 `<= 3`（严守 Anthropic 4 断点上限）；仅当 `static_blocks` 与 `session_blocks` 均空时才回退在 `tools[last]` 打断点。
     - `provider-openai-responses`：`flatten_text()`（按 `static -> session -> dynamic` 以 `\n\n` 确定性拼接）写入 `instructions`；非空 `cache_key` 写入顶层 `prompt_cache_key`。
     - `provider-openai-chat`：`flatten_text()` 写入 `messages[0]`（保持既有 `OpenAiChatConfig.system_role`），不发 `prompt_cache_key`。

2. **独立纯 Rust Crate `crates/prompt-kit` 与 4 级确定性编译器**
   - 新增工作区 crate `crates/prompt-kit`（首行 `#![forbid(unsafe_code)]`，`[lints] workspace = true`），仅依赖 `agent-core`、`workspace-sandbox`、`serde`、`serde_json`、`sha2` 与纯 Rust 轻量 YAML frontmatter 解析库（零 C FFI / 零异步运行时 / 零 HTTP / 零 DB / 零 Tauri 依赖），纳入 `harness/bin/lib/rust_deps.py` 禁用闭包与 `_FORBID_UNSAFE_CRATES`；仅允许 `agent-runtime` 依赖它，禁止被 `agent-core`、`runtime-dto`、`runtime-config` 或 `context-manager` 反向引用。
   - **4 级编译与单轮冻结**：
     - `L0`（`static_blocks`）：内置极简通用平台内核（`< 500` tokens，仅含诚实原则、工具协议、数据与指令隔离、安全底线，不含编程假设）；未选预设时直接以 L0 运行。
     - `L1`（`session_blocks`）：会话绑定可选 `Preset`（首发仅内置只读 `code-assistant`「代码助手」，允许复制派生与用户自建任意领域预设）+ 用户画像 `<app_config_dir>/profile.md` + 全局 Rules（`rules/*.md`）+ 生效技能 L1 索引（`name` + `description`）。
     - `L2`（`session_blocks`）：仅当会话绑定 `workspace_root` **且** `policy.json` 记为 `contentTrust == "trusted"` 时加载工作区规则（`.agents/rules/*.md`；当 `settings.externalInstructionsEnabled == true` 时再加载根目录 `AGENTS.md`，按规范化真实路径去重避免软链重复注入）、局部技能（`.agents/skills/`）与工作区快捷模板（`.agents/templates/*.md`，模板不进 `SystemPrompt`）；无工作区或未信任时 L2 为空。
     - `L3`（`dynamic_tail`）：仅含本地日期 `YYYY-MM-DD`（严禁放小时/分钟/秒破坏缓存）、当前 `ApprovalMode`、工作区绑定与信任状态及本轮显式 `/skill:<name>` 提示。
   - **确定性排序、防逃逸与显式预算**：全部发现目录按规范化 UTF-8 相对路径字典序排序；读取任何磁盘资产前均经 `workspace-sandbox` 校验规范化路径仍落在对应根（`<app_config_dir>` 或 `workspace_root`）内且为常规文件，并施加单文件读取上限 `256 KiB` 防内存耗尽；Rules 实行逐层 UTF-8 安全字符边界截断（单条 `8 KiB`、全局总计 `24 KiB`、空间总计 `32 KiB`），全部截断、解析错误或缺失预设（优雅降级至 L0）均生成结构化 `PromptDiagnostic` 供检视，绝不静默丢弃或阻断发消息。
   - **单次 Turn 快照冻结与 Preset 默认值边界**：`turn_runner/prep.rs` 在每轮第 0 步前冻结 `CompiledPrompt` 快照，整轮多步循环内不重扫磁盘；`PromptCacheKey` 取自 `preset_id` 与规范化 `workspace_root` 的确定性 SHA-256 前缀。Preset 声明的可选 `defaultModel` / `defaultReasoningEffort` / `defaultApprovalMode` 仅作为新建会话或空草稿切换预设时的初始建议值，绝不静默覆盖运行中会话的用户显式选择；`allowedTools` / `allowedSkills` 仅作白名单收窄，绝不放宽工具边界或审批。

3. **Schema v14、工作区一次性整体信任与配置收口**
   - SQLite 升至 `CURRENT_SCHEMA_VERSION = 14`（删库重建，无迁移）：`sessions` 表新增可空列 `preset_id TEXT`；`Storage` trait 与 `InMemoryStorage` 新增 `update_session_preset`（仅改 `preset_id`，不改 `updated_at_ms`）；`SessionSummaryDto`（`crates/runtime-dto/src/session.rs`）、`SendMessageInput` 与 `StartRunAck` 同步增补 `presetId`。
   - `crates/runtime-config`：`settings.json`（`AppSettingsConfig`）增 `defaultPresetId: Option<String>`（默认 `None`）与 `externalInstructionsEnabled: bool`（默认 `true`）；`policy.json` 的 `WorkspaceTrustEntryDto` 增 `contentTrust: Option<WorkspaceContentTrustDto>`（`#[serde(rename_all = "snake_case")]`，序列化为 `"trusted"` / `"untrusted"`，缺省 `None` 按未决拒绝即 fail-closed，`is_empty()` 与 `prune_forbidden_extra_dirs` 统一复用判空，`merge_workspace_entry` 冲突时 fail-closed 保留 `untrusted`），`RevokeTrustTargetDto` 增 `ContentTrust`（`All` 清空全部 4 项），新增专用 `set_workspace_content_trust` 命令（Rust 侧经 `WorkspacePathValidator` 与 `trust_paths_equivalent` 归并路径），维持 `SaveSecurityPolicyInput` 禁止写 `workspaceTrust` 的红线。
   - **一次性弹窗与安全边界（严守 ADR-0028）**：首次绑定 `contentTrust == None` 的外部目录弹出唯一一次 `Dialog`（默焦「暂不信任」，主动作「信任此工作区」），结果落盘后不再重复打扰，可在「安全与权限 → 工作区持久信任」与工作区胶囊随时切换或撤销。`contentTrust == trusted` 仅授权加载 L2 规则/技能/模板，绝不放宽 `ApprovalMode`、硬边界守卫、`protectedPaths` 或命令审批。

4. **标准 `SKILL.md` 渐进加载、受控只读工具与压缩存活**
   - 兼容 `agentskills.io` 目录结构（`SKILL.md` + 推荐旁路 `zach.yaml` 扩展 `displayName`/`icon`/`domains`/`invocation`/`requiredTools`/`restrictedTools`/`contextMode`，向下兼容 `SKILL.md` `metadata` 块，并存时 `zach.yaml` 优先）。同名优先级：`已信任空间级 > 用户全局 > 内置`。缺失 `requiredTools` 时从模型 L1 目录隐藏并记录诊断。
   - 在 `crates/prompt-kit` 实现两个 `ToolCapability::ReadOnly`、不依赖 `workspace_root` 的内置只读工具（仅当当前会话存在 `>= 1` 个可用技能时经 `approval/assembly.rs` 的 `extra_tools` 装配，零技能会话零 Schema Token 开销；两者 `Tool::extract_paths()` 均返回空切片，避免全局 `<app_config_dir>/skills/` 误触工作区外审批，沙箱由工具内部担保）：
     - `load_skill({ name })`：按索引加载已授权技能 `SKILL.md` 正文，以标准 `ToolResult` 进消息流（零修改 `system` 前缀）；若技能设 `invocation: manual_only` 且不在本轮 `SendMessageInput.explicitSkills` 白名单内，直接报错拒绝。
     - `read_skill_resource({ skill, path })`：仅允许读取**已激活且仍获当前作用域授权**技能目录下 `references/` 或 `assets/` 的相对路径 UTF-8 文本（单文件上限 `256 KiB`），经 `WorkspacePathValidator::new(canonical_skill_dir, &[])` 与规范化相对路径前缀校验阻断 `..`、绝对路径、符号链接逃逸与 `scripts/` 越界读取。`scripts/` 仅作被动文本，绝不隐式执行。
   - `SkillToolRestrictionHook`（实现 `Hook::before_tool`，置于 `crates/prompt-kit`，不触碰 `approval-policy` 守住 `G-11`）：仅对声明非空 `restrictedTools` 的已激活技能取允许交集返回 `Deny` 收窄（未声明该字段的技能既不收窄他人亦不放宽约束，`load_skill`/`read_skill_resource` 不受误锁），绝不跳过审批。
   - **活跃技能推导、轮内保活与压缩重注**：会话活跃技能由「最新压缩检查点 `CompactionDetails.active_skill_ids` + 检查点之后成功 `load_skill` 消息 + 本轮 `TurnState.history` 中新增成功 `load_skill` 调用」确定性按 LRU 推导（重启与会话回退天然一致，无需新建 SQLite 表）；`TurnRequest` 携带经信任校验的预授权技能快照与初始活跃 ID，由 `agent-core` 运行循环（`step.rs` / `compaction.rs`）实时同步并传入 `ContextInput`、`PostModelContextInput` 及 Auto/OverflowRecovery `CompactionRequest`；`CompactionDetails` 增 `active_skill_ids: Vec<String>`（存于既有 `details_json`，不再升 Schema 版本）；`context-manager` 的 `apply_micro_prune` 关联消息内 `ToolUse` 与 `ToolResult` 以豁免当前活跃技能的 `load_skill` 输出，并在 Auto / Manual / OverflowRecovery 压缩后的 `<conversation_summary>` 锚点消息后按 `4,000` tokens/技能、`16,000` tokens 总上限（按 LRU 保留、超长保留头部并标截断）重注 `<active_skills>`（仅重注当前仍获授权的技能）。

5. **快捷模板、本地资产安全 CRUD、IPC 分域与「静谧精密」UI 落点**
   - `templates/*.md`（frontmatter 含 `title`/`description`/`args`）按单遍扫描展开 `{{input}}`/`{{date}}`/`{{arg}}`（替换值不二次扫描防变量注入），直接展开为用户消息原文，绝不进入 `SystemPrompt` 与模型目录。
   - 本地资产写入统一校验 slug（`^[a-z0-9][a-z0-9_-]{0,63}$`，禁 Windows 保留名）与原子落盘；内置 `code-assistant` 只读禁写删；`import_skill_directory` 校验合法 `SKILL.md`、拒绝符号链接/重解析点并限制单包文件数（`<= 100`）与总大小（`<= 10 MiB`）；`open_prompt_assets_dir` 仅接受闭集枚举 `PromptAssetDirKind`，零前端路径入参。
   - **IPC 契约与预算守卫**：`src-tauri/src/commands.rs`（当前 487 行）拆为 `src-tauri/src/commands/` 子模块避免触及 650 行上限；`scripts/sync-ipc-types.ts` 新增第 7 域 `prompts`（`src/types/ipc-prompts.generated.ts` + `src/types/ipc-prompts.ts`）；全量仅新增 10 个命令（`43 -> 53`：`set_workspace_content_trust`、`list_presets`、`set_session_preset`、`get_effective_prompt_preview`、`get_prompt_assets_snapshot`、`save_prompt_asset`、`delete_prompt_asset`、`import_skill_directory`、`update_prompt_settings`、`open_prompt_assets_dir`），同步控制 `src-tauri/tests/`（上限 2953 行）与 `src/test/tauri-mock/`（上限 2000 行）不突破 `harness/policy.json`。
   - **UI 收口**：管理界面统一收口设置页第 5 分类「指令与技能」（4 子视图 `SegmentedControl`：`预设与画像`/`规则`/`技能`/`快捷模板`，复用 `SettingsGroup`/`SettingsRow`/`Dialog`/`CONTROL_WIDTH_CLASS`，接入全站 `SearchField`），左栏底部不膨胀；输入舱增轻量预设胶囊与 `/` 三分组菜单（系统命令/快捷模板/技能）；生效提示词与诊断挂载既有上下文 `shadow-popover` 内部（`ContextTokenBreakdown` 保持六模块之和等于 `used_tokens` 不变量，系统子分层在预览 DTO 中独立展示）；时间轴接入 `load_skill`/`read_skill_resource` 折叠行。

6. **P4 扩展边界（留给 M2/M3，不在本批建 `todo` 规格）**
   - `crates/prompt-kit` 预留 `AssetSource::CapabilityPack { pack_id }` 命名空间枚举槽位（`pack-id:item-id`）与规则条件触发接口（`paths:` / 未来空间上下文），待 M2 `ts-plugin-host` 与 M3 知识库落地时直接接入，不改变既有本地文件与 IPC 契约。

## 备选方案与放弃原因

1. **将系统提示词全部拼成单字符串并把已加载 Skill 拼入 `system`**：每次调用 `load_skill` 都会改写 `system` 前缀导致全前缀 KV Cache 失效，且无法在 Anthropic 区分全局 L0 与会话 L1/L2 断点。
2. **按文件维度弹窗信任单个 `AGENTS.md` / `SKILL.md`**：同一仓库下反复弹窗打扰用户，且另起信任表会与 ADR-0028 `policy.json` 割裂；改用目录级一次性整体确认并复用到 `WorkspaceTrustEntryDto`。
3. **在主工作台左栏底部新建「技能/提示词」一级导航页**：会挤占规划中 M2 `插件`、M3 `知识库` 与 `用量与审计` 入口；收口到设置页第 5 分类「指令与技能」既复用跨分类搜索又保持主画布极简。
4. **为每个资产类型提供细粒度增删改查 IPC（约 18+ 命令）**：会迅速击穿 `src-tauri/tests/`（2953 行）与 `src/test/tauri-mock/`（2000 行）预算；改用 6 个强类型粗粒度命令并配 `deny_unknown_fields`。

## 后果（好的和坏的）

- **正向后果**：补齐主链 `system: None` 空白，通用与代码双场景共享一套确定性分层缓存管线；无工作区会话同样具备 L0 内核、预设、全局规则、快捷模板与只读技能加载能力；14 个任务经 9 波次拆分且 5 个波次支持双 worktree 并行，每批生产 diff 严格落在 `<= 800` 行内，P1 垂直切片可独立实测后再铺开 P2/P3。
- **负向后果与注意点**：`T-149` 升至 SQLite Schema v14 会触发旧本地库重建（首个正式版前预期行为）；按 `test_guards.py` 实测 `origin/main` 基线，`src/test/tauri-mock/` 当前 `1965 / 2000` 行（余 35 行）、`src-tauri/tests/` 当前 `2927 / 2953` 行（余 26 行）、`e2e/*.spec.ts` 当前 `2918 / 2950` 行（余 32 行），前置波次须先收紧重复测试/Mock 夹具再加新命令与 E2E 断言，严禁放宽 `harness/policy.json`；`T-160`/`T-161` 并行合入时需在第二合入方做 1 行 `arch-baseline.json#dead_exports` rebase 对齐。

## 如何机械地守住这个决策

- `harness/bin/lib/rust_deps.py` 与 `crates/agent-core/tests/{manifest,layering}.rs`：锁死 `prompt-kit` 零异步/网络/DB/Tauri 闭包、`#![forbid(unsafe_code)]`、`[lints] workspace = true` 与禁止反向依赖。
- `crates/provider-{anthropic,openai-responses,openai-chat}` 单测：锁死 Anthropic 最多 2 个 `system` 缓存断点（总断点 `<= 3`）、`dynamic_tail` 零 `cache_control`、OpenAI Responses `prompt_cache_key` 透传与确定性拼接顺序。
- `crates/storage-sqlite/src/tests/schema.rs` 与 `memory_storage_parity.rs`：锁死 Schema v14 `sessions.preset_id` 与双存储对拍一致。
- `crates/prompt-kit` 安全单测与 `crates/context-manager` 压缩管线红区测试：锁死软链逃逸拦截、`256 KiB` 读上限、`8/24/32 KiB` UTF-8 安全截断诊断、`manual_only` 拒载、`read_skill_resource` 禁读 `scripts/`、`SkillToolRestrictionHook` 仅收窄、`4k/16k` 压缩重注预算与模板单遍无递归展开。
- `src-tauri/tests/{config_contract,ipc_contract/acl}.rs`、`scripts/sync-ipc-types.ts`、`src/test/frontend-hygiene.test.ts`、ESLint `design-guard` 与 `e2e/settings-providers-policy.spec.ts`：锁死 53 命令最小授权、7 域 TS 契约零漂移、控件宽度档位与亮/暗双模式合规。
