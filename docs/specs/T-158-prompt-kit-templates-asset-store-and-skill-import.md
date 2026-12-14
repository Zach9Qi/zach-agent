---
status: todo
updated: 2026-12-14
task: T-158
---

# T-158：`crates/prompt-kit` 快捷模板引擎、本地资产原子读写与技能目录安全导入

## 目标

在纯 Rust crate `crates/prompt-kit` 中补齐 P3 核心业务底座：实现 `templates/*.md` 发现解析与单遍安全变量展开、用户本地 Markdown/YAML 资产原子 CRUD 存储，以及带严格符号链接与体量护栏的外部 Skill 目录安全导入器（契约见 [ADR-0032](../architecture/adr/0032-prompt-and-skill-system.md) 第 5 节）。

## 范围

- **做**：
  - `crates/prompt-kit/`（仅改本 crate，与 `T-156` 在 Wave 6 双 worktree 并行零冲突）：
    - **快捷模板引擎（`templates.rs`）**：发现用户全局 `<app_config_dir>/templates/*.md` 与已信任工作区 `.zach/templates/*.md`（优先级 `已信任空间级 > 用户全局`，未信任工作区不扫）；解析 YAML frontmatter（`title`、`description`、`args: Vec<TemplateArgSpec>`）；实现单遍扫描变量展开器（支持 `{{input}}`、`{{date}}`、`{{argName}}`，替换值绝不二次扫描防变量注入）；模板绝不进入 `SystemPrompt` 与模型 L1 目录。
    - **本地资产原子 CRUD（`asset_store.rs`）**：统一 slug 校验（`^[a-z0-9][a-z0-9_-]{0,63}$`，拒绝 Windows 保留设备名 `CON`/`NUL`/`PRN`/`AUX`/`COM1..9`/`LPT1..9` 与路径分隔符；模板额外校验系统斜杠命令保留黑名单，至少禁止 `"compact"` 与 `"skill"` 防止与内置 `/compact` 或 `/skill:<name>` 冲突），支持原子读写（同目录临时文件 + 替换）与删除：
      - `profile.md`（读取与覆写/清空）；
      - 全局 `presets/<id>.md`（增改删；禁止修改或删除内置只读 `code-assistant`）；
      - 全局 `rules/<id>.md`（增改删与 `enabled` 开关更新）；
      - 全局 `templates/<id>.md`（增改删）；
      - 全局 `skills/<id>/` 删除（仅允许删除 `<app_config_dir>/skills/<id>` 内真实子目录，经规范化边界复核防软链误删外部目录）。
    - **外部 Skill 目录安全导入器（`skill_import.rs`）**：校验源路径为真实目录且根目录含合法可解析 `SKILL.md`；递归遍历时使用 `workspace-sandbox::is_symlink_or_reparse_link` 拒绝任意符号链接/重解析点；强制硬上限（文件数 `<= 100`、总字节 `<= 10 MiB`）；目标 ID 冲突默认报错（仅当显式 `overwrite == true` 时原子替换）；先复制至 `<app_config_dir>/skills/.tmp-*` 校验完整再原子落位（失败自动清理临时目录）。
- **不做**：
  - 不修改 `agent-core`、`context-manager`、`agent-runtime`、`runtime-dto`、`src-tauri/` 与前端（运行时接线与 6 个粗粒度 IPC 归 `T-159`）。

## 行为规格

1. **单遍模板变量展开与隔离**：给定模板正文 `"日期={{date}}\n内容={{input}}\n语言={{lang}}"`，当 `input` 本身包含字面量 `"{{date}}"` 或 `"{{lang}}"` 时，单遍展开器仅替换模板原始占位符，保留 `input` 中的字面量不二次展开；未知 `{{unknown}}` 原样保留；无论是否配置模板，`PromptCompiler` 产出的 `SystemPrompt` 与 L1 技能索引均不包含任何模板内容。
2. **Slug、内置斜杠保留名与内置预设只读保护**：保存/删除非法 ID（如 `"../evil"`、`"CON"`、`"My Preset"`、空串、超 64 字符）、尝试保存/删除 `"code-assistant"` 预设，或尝试保存/发现保留系统斜杠命令名（`"compact"`、`"skill"`）的模板时，返回明确 `InvalidInput` 错误（发现期记录冲突诊断并忽略）且磁盘零写入。
3. **原子落盘与损坏防护**：覆写已有 `presets/*.md` / `rules/*.md` / `templates/*.md` / `profile.md` 时先写同目录临时文件再原子替换，不留半截文件；生成带规范 YAML frontmatter 的可读 Markdown 且可被本 crate 解析器无损往返读取。
4. **Skill 导入安全护栏**：给定外部目录：① 缺少或含非法 `SKILL.md` 时拒绝导入；② 目录内任意子文件/子目录为符号链接或重解析点时拒绝导入；③ 文件数超过 `100` 或总字节超过 `10 MiB` 时拒绝导入；④ 目标已存在且 `overwrite == false` 时返回冲突错误；上述任一失败路径均确保 `<app_config_dir>/skills/` 无残留临时目录或部分写入。

## 验收项

| 编号 | 行为与结果 | 归属层 | 验证命令 |
|---|---|---|---|
| A1 | 模板发现优先级/未信任隔离、单遍防注入展开、slug 与内置只读保护、Markdown/YAML 原子读写往返及 Skill 导入 4 类安全护栏测试全绿 | `crates/prompt-kit` 单测 | `cargo test -p prompt-kit` |
| A2 | `crates/prompt-kit` 零违规依赖、`#![forbid(unsafe_code)]` 与单文件 `<= 650` 行门禁全绿 | 静态架构守卫 + 全量门禁 | `python harness/bin/hx.py gate` |

## 设计要点

- **Wave 6 并行零冲突**：本任务 100% 落在 `crates/prompt-kit/`，与同波次 `T-156`（仅改 `agent-core`/`context-manager`/`agent-runtime`/`runtime-dto`）零文件交集。
- **跨平台目录替换**：Windows 下 `fs::rename` 覆盖已存在非空目录会失败，技能 `overwrite: true` 导入须采用「临时目录落位 + 原目录移备份 + 新目录移正 + 清理备份（失败回滚）」确保原子性与跨平台兼容。

## 待澄清

- 无。
