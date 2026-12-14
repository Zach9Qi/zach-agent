---
status: draft
updated: 2026-12-14
---

# 统一提示词与技能（Prompt & Skill）体系设计方案

结论：为 `zach-agent` 建立面向通用与研发双场景的「**5 正交原语 + 4 级作用域 + 确定性分段编译器 + 受控技能工具**」统一体系。底层以本地可读 Markdown/YAML 为单一真源并原生兼容 `agentskills.io`（`SKILL.md`）与 `AGENTS.md`/`CLAUDE.md`，核心编排下沉至独立纯 Rust crate `crates/prompt-kit`（零 Tauri/DB/网络依赖），与既有 `context-manager`（ADR-0025）、`approval-policy`（ADR-0028）及规划中的 M2 `ts-plugin-host` 无冲突集成。

行业背景与主流 Agent 对比见 [主流 Agent 提示词管理与 Skill 加载体系调研](../archive/2026-12-prompt-and-skill-ecosystem-research.md)。

## 1. 本仓现状与结构缺口

基于 `origin/main`（`f16e67a`）核验，当前底座具备良好扩展基础，但提示词与技能层尚为空白：
1. **主链零系统提示词**：`crates/agent-runtime/src/runtime/turn_runner/prep.rs`、`context_support.rs` 与 `compact_ops.rs` 中 `system` 恒传 `None`；全仓仅 `crates/context-manager/src/pipeline/summarize.rs` 存在硬编码摘要提示词 `SUMMARY_SYSTEM_PROMPT`。
2. **协议层单块局限**：`crates/agent-core/src/ir/mod.rs` 的 `ModelRequest.system` 为单一 `Option<String>`，`crates/provider-anthropic/src/encode.rs` 仅支持单 `WireSystemBlock` 打 `ephemeral` 断点，无法区分全局稳定前缀、会话稳定区与动态区。
3. **无工作区与通用场景底座已就绪**：ADR-0028 已实现 `workspace_root: Option<PathBuf>` 解耦（未绑定目录时自动隐藏 6 个工作区工具），且前端 `src/features/chat/composer/slash-commands.ts`（T-121）已建好结构化 `/` 命令浮层与顶部命令胶囊，可直接承接模板与技能触发。
4. **缺口清单**：缺少角色预设、用户画像、作用域规则加载、标准 `SKILL.md` 渐进加载器、压缩期活跃技能重注、以及前端可观测的提示词/技能管理中心。

## 2. 统一概念模型：5 正交原语 + 1 分发包

为兼顾研发与非代码知识工作场景，避免概念混杂，系统只保留 5 个正交原语和 1 个组合分发包：

| 原语 | 核心职责 | 触发主体 | 注入位置 | 典型案例（通用 / 代码） |
|---|---|---|---|---|
| **Preset（角色预设）** | 定义“你是谁”、语气风格、思考框架、默认模型/推理强度、默认权限模式与允许工具/技能范围 | 用户建会话时选择（会话级绑定） | System `SessionStable` 段 | 通用助手 / 深度研究写作 / 数据分析 / 代码研发 |
| **Rule（常驻/条件规则）** | 必须遵守的个人偏好、组织规范、项目/空间约束 | 系统自动（常驻或按条件匹配） | 常驻进 System `SessionStable`；条件触发进消息尾 `<runtime_context>` | 用户画像偏好 / 品牌写作规范 / 仓库 `AGENTS.md` / `paths:` 代码规范 |
| **Skill（按需技能）** | 多步骤专业方法论 + 参考资料 + 可选脚本（标准 `SKILL.md`） | 模型按 L1 目录调用 `load_skill`，或用户 `/skill:<name>` 显式指定 | L1 索引进 System `SessionStable`；L2 正文经 `ToolResult` 或回合附注进消息流 | 财报拆解 / 合同审查 / 周报生成 / PR 审查 / SQL 调优 |
| **Prompt Template（快捷模板）** | 高频输入的结构化起手式，支持参数与变量替换（`{{input}}`/`{{date}}`） | 仅用户通过 `/` 菜单主动触发 | 展开为用户消息原文，**不进 System 与模型目录** | `/翻译润色`、`/会议纪要`、`/重构计划` |
| **Tool / Hook（执行器与护栏）** | 外部连接、数据检索、文件/终端动作与确定性安全拦截 | 模型调 Tool，内核触发 Hook | 工具 Schema 置请求最前；Hook 确定性拦截 | 内置 7 工具 / M2 TS 插件 & MCP / M3 知识库检索 |
| **Capability Pack（能力包，分发单位）** | 面向 M2 插件生态的打包容器，一次安装/启停整套领域能力 | 用户或企业包管理安装 | 按命名空间 `pack-id:item-id` 解包注册至上述 5 层 | 「企业法务包」「前端工程包」「数据分析包」 |

## 3. 作用域分层与优先级模型（兼容无工作区）

放弃纯 Code Agent 的“单维度目录树”，采用通用 4 级作用域模型：

1. **L0 平台内核层（Builtin Core，不可被工作区覆盖）**：极简系统基座（目标 `< 500` tokens），仅约束诚实原则、工具调用协议、数据与指令隔离原则及安全红线，不含“你是编程助手”假设。
2. **L1 角色与用户全局层（Preset + User Global）**：
   - 会话选定的 `Preset`（含人格与领域工作法，允许用户自定义或编辑）；
   - 用户画像 `profile.md`（称呼、语言、职业背景、常见偏好，对应 OpenClaw `USER.md`）；
   - 用户全局 Rules（`rules/*.md`）、全局 Skills（`skills/<id>/SKILL.md`）与快捷 Templates（`templates/*.md`）。
3. **L2 空间与上下文层（Optional Space：工作区目录 / 未来知识库）**：
   - 当会话绑定 `workspace_root` 时，按需加载项目级指令（优先 `.zach/rules/*.md`，可选兼容读取 `AGENTS.md` / `CLAUDE.md` 与 `.agents/skills/` / `.claude/skills/`）；
   - 当会话未绑定工作区时，L2 自动为空（零路径假设），完全平滑支持纯通用对话、研究写作与外部插件任务；
   - 未来 M3 知识库挂载后，每个知识库可作为独立 Space 挂载领域 Rules 与 Skills，与本地工作区共享同一 `SpaceContext` 抽象。
4. **L3 会话运行态层（Turn Dynamic）**：
   - 当前权限模式（`read_only`/`auto_edit`/`full_auto`）、是否有工作区与当前日期（仅精确到日期 `YYYY-MM-DD`，禁放分钟/秒破坏缓存）；
   - 本会话已激活的 Skills、按条件触发的 Rules、以及用户通过 `/skill:<name>` 点名的单轮强约束。

**冲突与预算原则**：
- 同名 Skill/Template 优先级：`空间级（经用户信任） > 用户全局 > 已安装能力包 > 内置`，并通过命名空间保留完整引用路径；
- Rules 采用**逐层显式预算**而非单一共享桶：例如单条 Rule 上限 `8 KiB`、全局 Rules 总上限 `24 KiB`、空间 Rules 总上限 `32 KiB`，超限时在诊断报告明确标注“已截断文件与字节数”，绝不静默丢弃子层规则。

## 4. 本地目录规范与开放标准兼容

全部用户资产落盘于 `app_config_dir`（跨平台可读可备份可 Git 管理），同时向下兼容开放生态：

```text
<app_config_dir>/
├── presets/                  # 角色预设：<id>.md（YAML frontmatter + 正文）
├── profile.md                # 用户个人画像与全局偏好（可选）
├── rules/                    # 全局常驻或条件规则：<name>.md
├── skills/                   # 全局技能（原生 agentskills.io 结构）
│   └── <skill-id>/
│       ├── SKILL.md          # 必填：标准 frontmatter (name, description, compatibility...)
│       ├── zach.yaml         # 可选扩展：displayName, icon, domains, invocation, requiredTools, contextMode
│       ├── references/       # 可选：按需读取的参考资料
│       ├── assets/           # 可选：模板与素材
│       └── scripts/          # 可选：辅助脚本（默认禁自动执行）
└── templates/                # 用户快捷指令：<name>.md（frontmatter 含 title, description, args）
```

**兼容策略**：
- **标准零锁定**：`SKILL.md` 严格遵守 `agentskills.io` 规范，用户把给 Claude Code / Codex / pi 写的 Skill 直接拖入 `skills/` 即可使用；`zach-agent` 特有字段放可选 `zach.yaml` 旁路文件，不破坏跨工具移植性。
- **工作区外部文件兼容**：设置中默认开启“兼容读取工作区 `AGENTS.md` / `.agents/skills/`”，可选开启兼容 `CLAUDE.md` / `.claude/skills/`；首次遇到未信任工作区的规则或技能时弹出静谧信任横幅，避免陌生仓库静默注入。

## 5. Prompt Compiler、KV Cache 与受控 Skill 机制

### 5.1 三段式 `SystemPrompt` 与多协议缓存映射
将 `agent-core` 的 `ModelRequest.system` 从 `Option<String>` 演化为 `Option<SystemPrompt>`（包含 `static_blocks: Vec<String>`、`session_blocks: Vec<String>`、`dynamic_tail: Option<String>`）：
- **Anthropic Messages**：`static_blocks` 合并为块 0（带 `cache_control: ephemeral`），`session_blocks` 合并为块 1（带 `cache_control: ephemeral`），`dynamic_tail` 为不打断点的块 2（充分利用 Anthropic 多断点缓存，且切换会话或工作区时仍复用块 0）。
- **OpenAI Responses / Chat Completions**：严格按 `static → session → dynamic` 确定性拼接，确保最长公共前缀稳定命中 Prefix Cache；Responses 协议可附带确定性 `prompt_cache_key`（基于 `preset_id + space_hash`）。
- **单次 Run 快照冻结**：一次 Turn 开始前由 `PromptCompiler` 生成冻结快照，多步工具循环内不重扫磁盘，避免中途改文件击穿缓存。

### 5.2 内置受控 `load_skill` / `read_skill_resource` 原语工具
借鉴 Claude Code 专用工具并适配 `zach-agent` 无工作区与沙箱模型：
- 新增两个纯只读内置工具（`ToolCapability::ReadOnly`，**不依赖 `workspace_root`**，无工作区会话同样可见）：
  1. `load_skill({ name: string })`：按索引 ID 加载对应 `SKILL.md` 正文，并登记至当前会话 `active_skills`；若该技能设 `invocation: manual_only`（等价 `disable-model-invocation: true`）且未被用户本轮显式点名，工具直接返回拒绝说明。
  2. `read_skill_resource({ skill: string, path: string })`：仅允许读取该已激活技能目录下 `references/` 与 `assets/` 内的相对路径文本/资源，经 `workspace-sandbox` 规范化强校验阻断 `..` 与符号链接逃逸。
- **为什么不放进 `system`**：加载后的 `SKILL.md` 正文作为标准 `ToolResult` 返回给模型，**零修改 `system` 前缀，完整保护 KV Cache**；同时在步骤时间轴里天然呈现“读取技能：`<展示名>`”观测节点。

### 5.3 与 `context-manager` 压缩存活深度联动
对接 ADR-0025 现有四层管线，避免长会话压缩后遗忘技能规范：
- `CompactionDetails`（或会话元数据）增记 `active_skill_ids: Vec<String>`；
- 当触发 Auto / Manual / OverflowRecovery 压缩时，`context-manager` 在构建合成锚点消息（`<conversation_summary>`）之后，按确定性预算重注当前会话仍活跃的 Skill 正文（单 Skill 上限 `4,000` tokens，总上限 `16,000` tokens，按最近使用保留、超长保留头部）；
- `ContextTokenBreakdown` 在 `system_tokens` 之下细化展示「基础内核 / 角色预设 / 规则 / 技能索引」占比，直接复用到前端上下文 Popover。

### 5.4 安全边界（严守 ADR-0028 只紧不松）
1. **指令不可提权**：任何 Preset、Rule 或 `SKILL.md` 均无法绕过 `ApprovalPolicyEngine` 第 1 步硬安全底线与第 6 步审批矩阵。
2. **`allowed-tools` 仅作校验与收窄**：Skill 声明的 `requiredTools` 用于前端提示缺少依赖工具（例如某 MCP 未安装）并在缺失时隐藏该 Skill；声明的 `restrictedTools` 可通过 `Hook::before_tool` 收窄本技能执行期工具集，绝不用于跳过审批。
3. **脚本不隐式执行**：`skills/<id>/scripts/` 默认仅为可读文本；若技能需要执行脚本，必须通过受控执行路径并受 `ApprovalMode` 与 `command-guard` 完整拦截。
4. **陌生工作区防注入**：来自未授权外部目录的 `AGENTS.md` 与局部 `skills/` 默认处于“待确认”状态，需用户在工作区横幅中显式启用，防止打开外部目录即触发间接 Prompt Injection。

## 6. Rust Workspace 落点与前端极简体验

### 6.1 Crate 边界映射（严守 ADR-0029 无环依赖）
| 层次 / Crate | 职责增量 | 依赖约束 |
|---|---|---|
| `crates/agent-core` | `ModelRequest.system` 演进为分段 `SystemPrompt`；`SessionRecord` 增 `preset_id: Option<String>`；`CompactionDetails` 增 `active_skills` | 仍保持零外部 IO/异步/YAML 依赖 |
| **新增 `crates/prompt-kit`** | 资产发现器（全局 + 可选空间）、`SKILL.md`/Preset/Rule/Template 解析与校验、冲突裁决与诊断、条件规则匹配、分段 `PromptCompiler`、以及内置 `load_skill`/`read_skill_resource` 工具实现 | 仅依赖 `agent-core`、`workspace-sandbox`、`serde`、`serde_json` 与轻量 YAML 解析；零 Tauri/DB/HTTP/Terminal 依赖 |
| `crates/runtime-config` | `settings.json` 增 `defaultPresetId`、`workspaceInstructionCompatibility` 与信任工作区清单；原子读写用户 Preset/Rule/Template 开关配置 | 仍为纯同步配置层 |
| `crates/runtime-dto` | 新增 `PresetDto`、`RuleSummaryDto`、`SkillSummaryDto`、`TemplateDto`、`PromptDiagnosticDto`、`EffectivePromptPreviewDto`，由 `ts-rs` 生成 TS 契约 | 零业务逻辑与 IO |
| `crates/context-manager` | 接入 `SystemPrompt` 精确分项计数与压缩期活跃技能重注 | 保持纯上下文管线边界 |
| `crates/agent-runtime` | 在 `turn_runner/prep.rs` 运行 `PromptCompiler`、装配 `load_skill` 工具、传递 `active_skills` 给压缩与 Trace；暴露管理与检视接口 | 无头编排，零 Tauri 依赖 |
| `src/`（React 前端） | ① 复用 T-121 `/` 菜单统一呈现「系统命令 / 快捷模板 / 显式技能」三分组；② 会话新建处提供静谧 Preset 选择器；③ 设置或独立管理抽屉提供「预设 / 规则 / 技能 / 模板」可视化编辑与导入；④ 上下文 Popover 新增「生效提示词与诊断检视」 | 严守苹果风静谧精密 Token，不做复杂流程画布 |

## 7. 建议分阶段垂直切片（供拍板后拆 Spec）

遵循 AGENTS.md“先交最小可运行垂直切片，涉后端/IPC 与纯 UI 拆 PR”原则，建议分 4 个独立里程碑落地：

| 阶段 | 核心交付 | 验收价值 |
|---|---|---|
| **P1：基础管线与 Preset/Rule 闭环** | `SystemPrompt` 三段 IR + 三协议缓存适配 + `crates/prompt-kit`（L0 内核 + Preset + `profile.md` + 全局/工作区 Rules + 预算诊断）+ 最小 Preset 选择与生效预览 | 补齐当前 `system: None` 空白，通用与代码会话立刻具备人格、偏好与项目规则能力 |
| **P2：标准 Skill 渐进加载与压缩存活** | `SKILL.md` 解析与兼容扫描 + 内置 `load_skill`/`read_skill_resource` 工具 + 时间轴技能卡片 + `context-manager` 压缩重注 + 工作区信任防注入 | 完整支持 `agentskills.io` 生态，零工作区会话同样可按需加载复杂技能 |
| **P3：Prompt Templates 与统一 `/` 交互** | `templates/*.md` 发现与变量展开 + 扩展 T-121 `/` 菜单为三分组（系统命令 / 快捷模板 / 技能）+ 桌面端可视化管理面板（增删改、启停、拖入导入） | 非技术知识工作者可无痛沉淀与复用高频任务提示词与技能 |
| **P4：M2 能力包与条件规则联动** | 对接 `ts-plugin-host` 实现 Capability Pack 命名空间打包；Skill 声明 `requiredTools`（MCP/插件依赖）；条件规则接入知识库（M3）与 `context: fork` 子 Agent 委托 | 形成完整可扩展企业桌面 Agent 平台生态 |

## 8. 待人类拍板的 4 个设计取舍

进入正式 ADR 与 P1 Spec 前，需确认以下 4 项产品边界：
1. **默认内置 Preset 集合**：首发内置几个预设（建议 3 个极简起点：`通用助手`、`代码研发`、`写作与研究`，避免选项过多造成选择疲劳）？
2. **外部仓库 `AGENTS.md` / `.agents/skills/` 信任策略**：打开新本地目录时，是「仅读取文本类 `AGENTS.md`、局部 `skills/` 需点击信任启用」，还是「两者均需首次点击信任」？
3. **管理界面导航落点**：提示词/预设/技能/模板的统一管理是作为左栏底部独立入口（如「能力库」），还是收进「设置」二级分类（与现有左栏极简入口数量权衡）？
4. **Skill 旁路扩展文件格式**：`zach-agent` 特有展示与策略字段是放独立 `zach.yaml`（严格保持 `SKILL.md` 零污染、类 Codex `agents/openai.yaml`），还是允许直接写在 `SKILL.md` 的 `metadata` 块中（单文件更轻便、但嵌套深）？建议**两者兼容、推荐 `zach.yaml`**。
