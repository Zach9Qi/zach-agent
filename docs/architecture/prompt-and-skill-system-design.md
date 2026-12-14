---
status: active
updated: 2026-12-14
---

# 统一提示词与技能（Prompt & Skill）体系设计方案

结论：为 `zach-agent` 建立面向通用与研发双场景的「**5 正交原语 + 4 级作用域 + 确定性分段编译器 + 受控技能工具**」统一体系。底层以本地可读 Markdown/YAML 为单一真源并原生兼容 `agentskills.io`（`SKILL.md`）与 `AGENTS.md`/`CLAUDE.md`；首发默认走极简通用内核并仅内置 1 个「代码助手」预设，同时开放自定义任意领域预设；外部目录首次打开时一次性整体确认工作区信任，管理界面收口至设置页独立分类「指令与技能」并复用输入舱胶囊与 `/` 菜单。核心编排下沉至独立纯 Rust crate `crates/prompt-kit`（零 Tauri/DB/网络依赖），与既有 `context-manager`（ADR-0025）、`approval-policy`（ADR-0028）及规划中的 M2 `ts-plugin-host` 无冲突集成。

行业背景与主流 Agent 对比见 [主流 Agent 提示词管理与 Skill 加载体系调研](../archive/2026-12-prompt-and-skill-ecosystem-research.md)。

## 1. 本仓现状与结构缺口

基于 `origin/main`（`f16e67a`）核验，当前底座具备良好扩展基础，但提示词与技能层尚为空白：
1. **主链零系统提示词**：`crates/agent-runtime/src/runtime/turn_runner/prep.rs`、`context_support.rs` 与 `compact_ops.rs` 中 `system` 恒传 `None`；全仓仅 `crates/context-manager/src/pipeline/summarize.rs` 存在硬编码摘要提示词 `SUMMARY_SYSTEM_PROMPT`。
2. **协议层单块局限**：`crates/agent-core/src/ir/mod.rs` 的 `ModelRequest.system` 为单一 `Option<String>`，`crates/provider-anthropic/src/encode.rs` 仅支持单 `WireSystemBlock` 打 `ephemeral` 断点，无法区分全局稳定前缀、会话稳定区与动态区。
3. **通用底座已就绪**：ADR-0028 已实现 `workspace_root: Option<PathBuf>` 解耦（未绑定目录时自动隐藏 6 个工作区工具）与 `policy.json` 的 `workspaceTrust` 管理；前端 `src/features/chat/composer/slash-commands.ts`（T-121）已建好结构化 `/` 浮层与顶部命令胶囊。
4. **缺口清单**：缺少角色预设、用户画像、作用域规则加载、标准 `SKILL.md` 渐进加载器、压缩期活跃技能重注、工作区整体内容信任机制，以及设置页与上下文检视入口。

## 2. 统一概念模型：5 正交原语 + 1 分发包

为兼顾研发与非代码知识工作场景，系统仅保留 5 个正交原语和 1 个组合分发包：

| 原语 | 核心职责 | 触发主体 | 注入位置 | 典型案例（通用 / 代码） |
|---|---|---|---|---|
| **Preset（角色预设）** | 定义角色定位、语气风格、工作方法、可选默认模型/推理强度、默认权限模式与允许工具/技能子集 | 用户建会话时选择（默认走 L0 通用空白态；首发仅内置 1 个「代码助手」，支持用户自建任意领域预设） | System `SessionStable` 段 | 默认通用 / 内置「代码助手」/ 用户自建「研究写作」「数据分析」 |
| **Rule（常驻/条件规则）** | 必须遵守的个人偏好、组织规范、项目/空间约束 | 系统自动（常驻或按条件匹配） | 常驻进 System `SessionStable`；条件触发进消息尾 `<runtime_context>` | 用户画像 `profile.md` / 写作规范 / 仓库 `AGENTS.md` / `paths:` 细则 |
| **Skill（按需技能）** | 多步骤专业方法论 + 参考资料 + 可选脚本（标准 `SKILL.md`） | 模型按 L1 目录调用 `load_skill`，或用户 `/skill:<name>` 显式指定 | L1 索引进 System `SessionStable`；L2 正文经 `ToolResult` 进消息流 | 财报拆解 / 合同审查 / 周报生成 / PR 审查 / SQL 调优 |
| **Prompt Template（快捷模板）** | 高频输入的结构化起手式，支持参数与变量替换（`{{input}}`/`{{date}}`） | 仅用户通过 `/` 菜单主动触发 | 展开为用户消息原文，**不进 System 与模型目录** | `/翻译润色`、`/会议纪要`、`/重构计划` |
| **Tool / Hook（执行器与护栏）** | 外部连接、数据检索、文件/终端动作与确定性安全拦截 | 模型调 Tool，内核触发 Hook | 工具 Schema 置请求最前；Hook 确定性拦截 | 内置 7 工具 / M2 TS 插件 & MCP / M3 知识库检索 |
| **Capability Pack（能力包，分发单位）** | 面向 M2 插件生态的打包容器，一次安装/启停整套领域能力 | 用户或企业包管理安装 | 按命名空间 `pack-id:item-id` 解包注册至上述 5 层 | 「企业法务包」「前端工程包」「数据分析包」 |

## 3. 作用域分层、优先级与工作区一次性整体信任

放弃纯 Code Agent 的“单维度目录树”，采用通用 4 级作用域模型：

1. **L0 平台内核层（Builtin Core，不可覆盖）**：极简系统基座（目标 `< 500` tokens），仅约束诚实原则、工具调用协议、数据与指令隔离原则及安全红线，不含“编程助手”假设。会话未选 Preset 时直接以 L0 作为通用助手运行。
2. **L1 角色与用户全局层（Preset + User Global）**：
   - 会话绑定的可选 `Preset`（首发仅内置 `code-assistant`「代码助手」，用户可在同一格式下自由增建非代码或垂直领域预设）；
   - 用户画像 `profile.md`（称呼、语言、职业背景、个人偏好）；
   - 用户全局 Rules（`rules/*.md`）、全局 Skills（`skills/<id>/SKILL.md`）与快捷 Templates（`templates/*.md`）。
3. **L2 空间层（Optional Space：工作区目录 / 未来知识库）**：
   - 未绑定 `workspace_root` 时，L2 自动为空（零路径假设），平滑服务纯通用问答、研究写作与外部插件任务；
   - 绑定本地目录且**该工作区已获整体信任**时，自动加载项目指令（`.zach/rules/*.md`、兼容 `AGENTS.md` / `CLAUDE.md`）与局部技能（`.zach/skills/`、兼容 `.agents/skills/` / `.claude/skills/`）；
   - 未来 M3 知识库挂载后，每个知识库作为独立 Space 复用同一 `SpaceContext` 抽象。
4. **L3 会话运行态层（Turn Dynamic）**：当前权限模式、绑定状态、日期（仅精确到 `YYYY-MM-DD`，不放分钟/秒破坏缓存）、本会话已激活 Skills、条件触发 Rules 与用户本轮 `/skill:<name>` 点名。

**外部目录一次性整体信任闭环（不重复打扰）**：
- **触发时机**：用户首次在会话中绑定/打开一个尚未记录内容信任态的外部目录时，弹出**唯一一次**标准 `Dialog` 确认（默认焦点落安全侧「暂不信任」，右侧青瓷松石主动作「信任此工作区」），说明“信任后将自动加载该目录内的规则文件与局部技能；文件写入与终端命令仍按会话权限模式审批”。
- **持久存储与统一收口**：决策结果（`contentTrust: "trusted" | "untrusted"`）写入 `policy.json` 既有 `workspaceTrust[workspaceKey]` 条目，直接复用现有 `workspace_roots_equivalent` 归并逻辑与「设置 → 安全与权限 → 工作区持久信任」（`SecurityWorkspaceTrustGroup`）展示与撤销入口，不另起第二套信任表。
- **不重复打扰**：无论用户选「信任」还是「暂不信任」，后续在该目录新建会话、重新打开或目录新增 `AGENTS.md`/局部技能时**均不再重复弹窗**；用户可随时在输入舱工作区胶囊或「安全与权限」中一键切换或撤销。

**冲突与预算原则**：
- 同名 Skill/Template 优先级：`已信任空间级 > 用户全局 > 已安装能力包 > 内置`，并通过命名空间保留完整引用；
- Rules 采用**逐层显式预算**（单条上限 `8 KiB`、全局总上限 `24 KiB`、空间总上限 `32 KiB`），超限时在诊断报告明确标注“已截断文件与字节数”，绝不静默丢弃子层规则。

## 4. 本地目录规范与开放标准兼容

全部用户资产落盘于 `app_config_dir`（跨平台可读可备份可 Git 管理），同时向下兼容开放生态：

```text
<app_config_dir>/
├── presets/                  # 角色预设：<id>.md（YAML frontmatter + 正文）
├── profile.md                # 用户个人画像与全局偏好（可选）
├── rules/                    # 全局常驻或条件规则：<name>.md
├── skills/                   # 全局技能（原生 agentskills.io 结构）
│   └── <skill-id>/
│       ├── SKILL.md          # 必填：标准 frontmatter (name, description, compatibility, metadata...)
│       ├── zach.yaml         # 推荐旁路扩展：displayName, icon, domains, invocation, requiredTools, contextMode
│       ├── references/       # 可选：按需读取的参考资料
│       ├── assets/           # 可选：模板与素材
│       └── scripts/          # 可选：辅助脚本（默认禁自动执行）
└── templates/                # 用户快捷指令：<name>.md（frontmatter 含 title, description, args）
```

**兼容策略**：`SKILL.md` 严格遵守 `agentskills.io` 标准；`zach-agent` 扩展字段**推荐放在旁路 `zach.yaml`（保持上游 `SKILL.md` 零污染），同时向下兼容从 `SKILL.md` 的 `metadata` 块读取**，若两者同时存在以 `zach.yaml` 为准。

## 5. Prompt Compiler、KV Cache 与受控 Skill 机制

### 5.1 三段式 `SystemPrompt` 与多协议缓存映射
将 `agent-core` 的 `ModelRequest.system` 从 `Option<String>` 演化为 `Option<SystemPrompt>`（`static_blocks` / `session_blocks` / `dynamic_tail`）：
- **Anthropic Messages**：`static_blocks` 合并为块 0（带 `cache_control: ephemeral`），`session_blocks` 合并为块 1（带 `cache_control: ephemeral`），`dynamic_tail` 为不打断点的块 2，切换会话或工作区仍复用块 0；
- **OpenAI Responses / Chat Completions**：严格按 `static → session → dynamic` 确定性拼接，确保最长公共前缀命中 Prefix Cache；Responses 协议附带确定性 `prompt_cache_key`（基于 `preset_id + space_hash`）；
- **单次 Run 快照冻结**：一次 Turn 开始前由 `PromptCompiler` 冻结快照，多步工具循环内不重扫磁盘。

### 5.2 内置受控 `load_skill` / `read_skill_resource` 原语工具
新增两个纯只读内置工具（`ToolCapability::ReadOnly`，**不依赖 `workspace_root`**，无工作区会话同样可用）：
1. `load_skill({ name: string })`：按索引 ID 加载已授权 Skill 的 `SKILL.md` 正文，登记至当前会话 `active_skills`；若技能设 `invocation: manual_only`（等价 `disable-model-invocation: true`）且未被用户本轮显式点名，工具直接拒绝。
2. `read_skill_resource({ skill: string, path: string })`：仅允许读取该已激活技能目录下 `references/` 与 `assets/` 的相对路径文件，经 `workspace-sandbox` 规范化强校验阻断 `..` 与符号链接逃逸。

加载后的 `SKILL.md` 正文以标准 `ToolResult` 进消息流，**零修改 `system` 前缀以保护 KV Cache**，并在时间轴自然生成“加载技能：`<展示名>`”观测节点。

### 5.3 与 `context-manager` 压缩存活深度联动
- `CompactionDetails` 增记 `active_skill_ids: Vec<String>`；
- 触发 Auto / Manual / OverflowRecovery 压缩时，`context-manager` 在 `<conversation_summary>` 锚点后按确定性预算重注仍活跃的 Skill 正文（单 Skill 上限 `4,000` tokens，总上限 `16,000` tokens，按最近使用保留、超长保留头部）；
- `ContextTokenBreakdown` 细化展示 `system_tokens` 内的基础内核 / 角色预设 / 规则 / 技能索引占比。

### 5.4 安全边界（严守 ADR-0028 只紧不松）
1. **信任不等于免审批**：工作区整体信任仅控制是否加载该目录的指令与技能，绝不放宽 `ApprovalMode`、硬安全底线与命令/越界路径审批。
2. **`allowed-tools` 仅作校验与收窄**：Skill 声明的 `requiredTools` 用于缺失工具时隐藏该技能并提示依赖；`restrictedTools` 通过 `Hook::before_tool` 收窄执行期工具集，绝不跳过审批。
3. **脚本不隐式执行**：`skills/<id>/scripts/` 默认仅为可读文本；任何脚本执行均须走受控执行路径并受 `ApprovalMode` 与 `command-guard` 拦截。

## 6. Rust Workspace 与「静谧精密」UI 落点

### 6.1 Crate 边界映射（严守 ADR-0029 无环依赖）
| 层次 / Crate | 职责增量 | 依赖约束 |
|---|---|---|
| `crates/agent-core` | `ModelRequest.system` 演进为分段 `SystemPrompt`；`SessionRecord` 增 `preset_id: Option<String>`；`CompactionDetails` 增 `active_skills` | 零外部 IO/异步/YAML 依赖 |
| **新增 `crates/prompt-kit`** | 资产发现器（全局 + 已信任空间）、`SKILL.md`/`zach.yaml`/Preset/Rule/Template 解析与诊断、逐层预算裁决、条件规则匹配、分段 `PromptCompiler` 与 `load_skill`/`read_skill_resource` 工具实现 | 仅依赖 `agent-core`、`workspace-sandbox`、`serde`、`serde_json` 与轻量 YAML 解析；零 Tauri/DB/HTTP/Terminal 依赖 |
| `crates/runtime-config` | `settings.json` 增 `defaultPresetId` 与外部指令兼容开关；`policy.json` 的 `WorkspaceTrustEntry` 增 `contentTrust: Option<WorkspaceContentTrust>` | 仍为纯同步配置层 |
| `crates/runtime-dto` | 新增 `PresetDto`、`RuleSummaryDto`、`SkillSummaryDto`、`TemplateDto`、`PromptDiagnosticDto`、`EffectivePromptPreviewDto`，由 `ts-rs` 生成 TS 契约 | 零业务逻辑与 IO |
| `crates/context-manager` | 接入 `SystemPrompt` 分项计数与压缩期活跃技能重注 | 保持纯上下文管线边界 |
| `crates/agent-runtime` | 在 `turn_runner/prep.rs` 冻结编译、装配受控技能工具、写入压缩与 Trace；校验工作区内容信任态 | 无头编排，零 Tauri 依赖 |

### 6.2 UI 架构与交互落点（对齐 `docs/design/patterns.md`）
遵循「左栏极简不挤占 M2/M3 固定入口、配置维护收口设置全页、高频使用原位融入输入舱」原则：
1. **管理中心收口至设置页独立分类「指令与技能」**：
   - 主工作台左栏底部保持极简（仅保留现有 `设置`，把左栏位置留给规划中的 M2 `插件`、M3 `知识库` 与 `用量与审计`，避免左栏底部膨胀）；
   - 设置页左侧分类由 4 项扩为 5 项：`通用` / `模型广场` / **`指令与技能`** / `安全与权限` / `关于`，天然接入全站 `SearchField` 跨分类即时搜索；
   - 右侧 `760px` 画布顶部以 `SegmentedControl` 切 4 个子视图（`预设与画像` / `规则` / `技能` / `快捷模板`），内部统一复用 `SettingsGroup`、`SettingsRow`、`Switch`、`field`（240px）宽度档与 `Dialog` 编辑表单（禁卡片套卡片、禁多余说明文案、即时保存优先），并支持「打开目录」或拖拽导入标准 Skill 目录。
2. **工作区整体信任收口至既有「安全与权限」与首次弹窗**：
   - 首次绑定未决信任的外部目录时，以标准 `Dialog`（`src/lib/ui/dialog.tsx`）做一次性整包确认，默焦安全侧「暂不信任」，主动作「信任此工作区」；
   - 持久化状态直接展示在「安全与权限 → 工作区持久信任」（`SecurityWorkspaceTrustGroup`）每个工作区区块内（与命令前缀、额外目录、外部工具并列，可一键切换或清空），绝不造第二套工作区信任管理页。
3. **主对话高频交互零打扰融合**：
   - **预设切换**：输入舱底部工具行新增轻量预设胶囊（默认“通用”，可切内置「代码助手」或自建预设；浮层右上配线性图标直达「设置 → 指令与技能」，与模型胶囊跳模型广场完全同构）；
   - **模板与显式技能**：扩展 T-121 `SlashCommandMenu` 为「系统命令 / 快捷模板 / 技能」三分组，复用既有 `bg-accent-tint` 顶部命令胶囊与 3 条退出路径；
   - **生效提示词可观测**：在现有上下文指标带 `shadow-popover` 内部增加「查看生效提示词与诊断」只读展开/弹窗，列出实际送模分段、来源文件与预算截断警告，不新增画布按钮。

## 7. 分阶段垂直切片路线图（供拆 ADR 与 Spec）

遵循“最小可运行垂直切片 + 涉后端/IPC 与纯 UI 拆 PR”原则，按 4 阶段推进：

| 阶段 | 核心交付 | 验收价值 |
|---|---|---|
| **P1：基础管线、内置代码助手预设与工作区一次性信任** | `SystemPrompt` 三段 IR + 三协议缓存适配 + `crates/prompt-kit`（L0 内核 + 内置「代码助手」Preset + `profile.md` + 全局/已信任空间 Rules + 预算诊断）+ `WorkspaceContentTrust` 契约与首次确认 Dialog + 输入舱预设胶囊 | 补齐当前 `system: None` 空白，通用与代码会话立刻具备预设、画像、项目规则与安全信任闭环 |
| **P2：标准 Skill 渐进加载与压缩存活** | `SKILL.md` + `zach.yaml` 发现解析 + 内置 `load_skill`/`read_skill_resource` 工具 + 时间轴技能加载行 + `context-manager` 压缩重注 | 完整兼容 `agentskills.io` 生态，无工作区会话同样可按需加载复杂技能且压缩不丢失 |
| **P3：快捷模板、统一 `/` 三分组与设置管理页** | `templates/*.md` 发现与变量展开 + 扩展 T-121 `/` 菜单为三分组 + 设置页「指令与技能」4 子视图与上下文 Popover 生效提示词检视 | 非技术知识工作者可无痛沉淀与管理任意领域的预设、规则、技能与快捷模板 |
| **P4：M2 能力包与条件规则联动** | 对接 `ts-plugin-host` 实现 Capability Pack 命名空间打包；Skill 声明 `requiredTools`（MCP/插件依赖）；条件规则接入 M3 知识库与 `context: fork` 子 Agent 委托 | 形成完整可扩展企业桌面 Agent 平台生态 |
