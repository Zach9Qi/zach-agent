---
status: active
updated: 2026-12-14
---

# 主流 Agent 提示词管理与 Skill 加载体系调研

结论：主流 Agent 已收敛为「**分层稳定系统提示词（保 KV Cache）+ 作用域级常驻规则 + 开放标准 `SKILL.md` 三层渐进披露 + 确定性工具/权限护栏**」四元架构。纯 Code Agent 依赖 Git 根目录与通用文件 `read` 工具的假设，在面向写作、研究、数据分析与企业业务协同的通用桌面 Agent 中会失效，必须解耦“角色预设、作用域规则、按需技能、快捷模板、外部工具”五类原语。

配套设计方案见 [统一提示词与技能体系设计方案](../architecture/prompt-and-skill-system-design.md)。

## 1. 主流体系核心机制横向对比

| 维度 | Claude Code | OpenAI Codex CLI | pi-agent (`pi-mono`) | OpenCode / OpenClaw |
|---|---|---|---|---|
| 核心哲学 | 强工程化闭环，极致优化 Prompt Cache 与平台一体化 | 开放标准优先，显式配置与硬字节预算控制 | 极简微内核（`<1000` token + 4 工具），全部透明可插拔 | OpenCode 强调 Agent/Mode/Permission；OpenClaw 拆分人格、用户画像与规程 |
| 系统提示词组装 | Pipeline 分段拼接：Static Prefix（全局/项目缓存）→ Dynamic Suffix；中途纠偏走 `<system-reminder>` | Base instructions（可由 `model_instructions_file` 覆写）+ Developer instructions + 项目指令 | `buildSystemPrompt` 分段 + `SYSTEM.md` 替换 / `APPEND_SYSTEM.md` 追加 + `before_agent_start` Hook 动态补丁 | OpenCode 按主 Agent 切换系统提示词；OpenClaw 启动加载 `SOUL.md`/`USER.md`/`AGENTS.md` |
| 常驻规则与层级 | 6 层：组织 Managed → `~/.claude/CLAUDE.md` → 仓库 `CLAUDE.md` → `.claude/rules/*.md`（支持 `paths:` glob）→ `CLAUDE.local.md` → Auto Memory（首 200 行 / 25 KB） | `~/.codex/AGENTS.md` → Git root 到 CWD 逐级合并；同级 `AGENTS.override.md` 短路替代 `AGENTS.md`；总链上限 `project_doc_max_bytes`（默认 32 KiB） | `~/.pi/agent/AGENTS.md` → 父目录到 CWD 递归拼接；兼容读取 `CLAUDE.md` | OpenCode 加载全局与项目 `AGENTS.md`；OpenClaw 额外区分 `SOUL.md`（人格）与 `MEMORY.md`（长期记忆） |
| Skill 发现与加载 | Tier 1 索引清单 → Tier 2 内置 **`Skill` 专用工具**注入正文（支持 `disable-model-invocation`、`context: fork`、`allowed-tools`）→ Tier 3 按需读资源/跑脚本 | Tier 1 扫描 `.agents/skills` 与 `~/.codex/skills` → Tier 2 `$skill` 显式调用或语义匹配读 `SKILL.md` → Tier 3 资源/脚本；`agents/openai.yaml` 声明 UI 与 MCP 依赖 | 遵循 `agentskills.io`：Tier 1 `<available_skills>` XML 进系统提示词 → Tier 2 用通用 `read` 工具读 `SKILL.md` 或 `/skill:<name>` 手动展开 | OpenCode 内置 `skill` 工具按需读取并受权限表约束，兼容 `.claude/skills` 与 `.agents/skills` |
| 压缩后 Skill 存活 | 显式重注机制：压缩后重注已激活 Skill 正文（单 Skill 限 5k tokens，总量限 25k，FIFO 淘汰，头保留尾截断） | 无独立重注层，依赖摘要保留或下轮重新读取 | 核心不硬编码，交由扩展在压缩钩子中自行保留 | 多数缺少显式重注，长会话压缩后易丢失既有流程约束 |
| 快捷模板 / 命令 | 早期 `.claude/commands/` 逐步与 Skills 融合，支持 `/name` 与 `$ARGUMENTS` | `custom_prompts`、CLI `--skill` 与 `$skill` | 严格分离：`Prompt Templates`（`.pi/prompts/*.md`，`/name` 纯用户宏，不进模型目录）与 `Skills` 互不污染 | 自定义命令与子 Agent `@mention` 分工 |
| 组合分发单元 | Plugin（`.claude-plugin/plugin.json`）统一打包 Skills + Agents + Hooks + Commands + MCP | Skill 目录 + `agents/openai.yaml` 声明外部 MCP Tool 依赖；`config.toml` Profiles 切运行配置 | Pi Packages（npm / git）统一打包 Extensions + Skills + Prompt Templates + Themes | Plugin / Agent Bundle |

## 2. 决定工程成败的 6 项底层机制

### 2.1 Prompt Cache 亲和的提示词分层
Anthropic Messages 的缓存前缀严格按 `Tools → System → Messages` 逐段求值，OpenAI Responses / Chat Completions 亦依赖最长公共前缀命中。
- **反模式**：把当前时间戳、活跃状态、随机顺序工具列表或中途激活的 Skill 正文直接拼进 `system` 头部，每步改变 1 字节就会击穿整条前缀缓存，直接拉高延迟与费用。
- **主流解法**：
  1. 工具定义列表确定性排序并在会话内尽量稳定；
  2. 系统提示词划分为 **Static Core（跨会话稳定）→ Session Stable（会话级稳定：角色预设、全局/空间规则、Skill 摘要目录）→ Dynamic Tail（尽量缩到最小或移除）**；
  3. 回合中途变化的信息（条件规则、激活的 Skill 正文、状态纠偏）通过消息流末尾的 `ToolResult` 或结构化提醒块（如 Claude Code 的 `<system-reminder>`）追加，保证上游前缀 100% 稳定。

### 2.2 分层指令合并与预算陷阱
- **优先级方向**：业界统一采用「越具体越优先」（平台内核 → 组织策略 → 用户全局 → 空间/仓库根 → 子目录/本地覆盖），在拼接顺序上把更具体的层放在后面（近因效应）或用显式节标题标明优先级。
- **Codex 的 32 KiB 教训**：Codex 的 `project_doc_max_bytes` 为整条目录链共享累积预算。若根仓库 `AGENTS.md` 过大，会静默吃光预算导致子目录规则被截断却无显式提示。正确做法是**单层上限 + 总预算告警 + 检视器可见**，禁止静默丢弃。
- **条件规则（Path / Context Scoped Rules）**：Claude Code 的 `.claude/rules/*.md` 支持 `paths:` glob，仅在触及匹配文件时才注入规则，把“必须常驻的短规则”与“特定领域细则”解耦，大幅降低基线 Token 占用。

### 2.3 开放标准 `agentskills.io` 与三层渐进披露
`agentskills.io` 已成为事实跨平台标准（获 Claude Code、Codex、Cursor、Gemini CLI、pi、OpenCode 共同支持），核心目录约定为：
```text
<skill-name>/
├── SKILL.md          # 必填：YAML frontmatter (name, description, compatibility, metadata...) + Markdown 正文
├── references/       # 可选：深度参考资料，执行期按需读取
├── assets/           # 可选：模板与静态素材
└── scripts/          # 可选：可执行辅助脚本
```
三层渐进披露把上下文开销压到最低：**Tier 1（启动期）**仅注入 `name` 与 `description`（约 30～50 tokens/项）；**Tier 2（激活期）**仅在语义命中或用户点名时读取 `SKILL.md` 正文；**Tier 3（执行期）**按正文指引按需读取 `references/` 或运行 `scripts/`。

### 2.4 专用 `Skill` 工具 vs 通用 `read` 工具
`pi-agent` 采用通用 `read` 工具读 `SKILL.md`，在极简 CLI 编码器中成立，但存在四项结构缺陷：
1. **依赖文件工具存在**：非代码会话（未绑定工作区、无文件工具）无法加载任何技能；
2. **撞击沙箱路径边界**：用户全局 Skill 目录位于当前工作区之外，普通 `read` 会触发越界审批或迫使放宽文件沙箱；
3. **丢失激活态与压缩存活**：内核无法区分“读了普通文档”和“激活了作业技能”，上下文压缩后技能规范被总结丢失；
4. **缺少可观测与调用治理**：无法针对 `disable-model-invocation: true` 做硬拦截，也难以在时间轴里独立审计技能加载。
因此 Claude Code 与 OpenCode 均选择**内置受控专用 `Skill` 工具**作为 Tier 2/3 入口，既隔离宿主文件系统，又天然串联压缩存活与可观测 Trace。

### 2.5 边界清晰：Skills ≠ Prompt Templates ≠ Rules ≠ MCP
- **Rules（常驻/条件规则）**：约束性背景知识，由系统自动挂载，无须模型决定是否触发；
- **Skills（作业规程）**：多步骤专业方法论（How to do），进入模型发现目录，按需触发，支持附带资料与脚本；
- **Prompt Templates（快捷模板）**：面向人类的输入宏（如 `/周报`、`/会议纪要`），仅负责参数展开成用户消息，**不进模型发现目录**，避免几十条个人常用模板稀释模型注意力；
- **Tools / MCP / Plugins（执行器与连接器）**：提供实时数据与动作能力（What to touch）。Codex 通过 `agents/openai.yaml` 声明 Skill 依赖的 MCP Tool，将“方法论（Skill）”与“外部连接（MCP）”正交解耦。

### 2.6 安全边界与间接 Prompt Injection
桌面端 Agent 具备用户本机身份，且经常读取陌生文档、邮件、网页与外部仓库（非代码场景下不可信输入占比更高）。调研显示三类风险必须由宿主确定性拦截，不能指望模型自律：
1. **工具/元数据投毒**：恶意 Skill 在 `description` 植入劫持指令；
2. **工作区指令提权**：陌生目录中的 `AGENTS.md` 或局部 Skill 试图覆盖系统护栏或静默放行高危命令；
3. **`allowed-tools` 误用**：若把 `SKILL.md` 中的 `allowed-tools` 当作“免审批白名单”，间接注入即可借壳越权。安全实践要求 `allowed-tools` 只能校验依赖或收窄权限，绝不可放宽宿主审批策略。

## 3. 超越 Code Agent：通用桌面 Agent 的 5 个架构断层

当产品同时服务研发人员与通用知识工作者（研究写作、文档整理、数据分析、业务协同）时，纯 Code Agent 架构在 5 处出现断层：

| 断层维度 | 纯 Code Agent 隐含假设 | 通用桌面 Agent 真实场景 | 架构演进方向 |
|---|---|---|---|
| **工作空间** | 必有 Git 仓库与 CWD 目录 | 大量任务无本地目录（纯问答、网页/知识库研究、跨应用处理），或仅挂载普通文档夹 | 作用域抽象为「用户全局 + 可选空间（本地目录 / 知识库 / 项目空间）」，无工作区平滑运行 |
| **角色定位** | 单一写死的“软件工程师”人格与工具集 | 写作编辑、数据分析、法务审阅、产品研究、研发助手需要截然不同的风格与工具集 | 引入一等概念 **Agent Preset（角色预设）**，分离内核规约与角色人格/默认工具/默认技能 |
| **条件触发** | 规则仅靠 `paths:` 文件路径 glob 触发 | 非代码任务没有源码文件路径，却有明确的预设、挂载知识库、活跃工具与任务域 | 规则条件扩展为多维匹配器（`presets` / `paths` / `tools` / `knowledgeBases`） |
| **技能加载** | 模型持有 `read` + `bash` 自由读盘跑脚本 | 知识工作会话默认无代码读写与终端工具，也不应暴露全局目录路径 | 提供零工作区依赖的只读内置原语 `load_skill` / `read_skill_resource`，脚本执行走独立受控沙箱与审批 |
| **管理交互** | 开发者手写 Markdown/YAML 与隐藏目录 | 非技术用户不理解 `.agents/` 目录树，却需要直观增删角色、模板、开关技能与排查生效项 | **本地 Markdown/YAML 为单一真源 + 桌面端静谧可视化管理中心 + 生效提示词检视器** |
