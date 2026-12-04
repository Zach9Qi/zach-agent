---
status: todo
updated: 2026-12-04
task: T-032
---

# T-032 内置工具调用的语义化展示

## 目标
步骤时间轴和运行态胶囊里的内置工具调用，显示为中文动作加精简目标，例如“读取 src/main.tsx · 第 1–200 行”“运行 cargo test”。展开后按工具类型显示：文件内容预览、编辑差异、目录清单，或终端命令、输出与退出码。未知工具保持现有的通用展示。

## 背景与现状
- `src/features/chat/StepTimeline.tsx:179` 的 `ToolRow` 直接把 `call.toolName` 当作动作文字（如 `terminal_exec`），目标取 `describeToolTarget`（`trace-steps.ts:216`，按 `path`/`cmd`/`command` 等键挑第一个字符串）。展开后是“入参”（`JSON.stringify`）和“出参”两段 `<pre>`，区域名为 `` `${toolName} 的入参与出参` ``（`StepTimeline.tsx:199`）。图标由 `toolIcon`（`:38`）按名字的正则猜测。
- 运行态胶囊文字来自 `describeRunningAction`（`trace-steps.ts:171`），格式为 `正在执行 <toolName> <target>`。
- 实际内置工具名和入参（以 crates 为准）：
  - `tool-fs`（`crates/tool-fs/src/lib.rs:27-33`）：
    - `file_read { path, offset?, limit? }`：成功输出为每行带 `N| ` 前缀的文本，超限时附 `[已截断：共 N 行，当前展示第 A-B 行；…]`；
    - `file_write { path, content }`：输出 `已写入 N 字节到 P`；
    - `file_edit { path, old_string, new_string, replace_all? }`：输出 `已在 P 中替换 N 处匹配（共 M 字节）`；
    - `file_list { path, max_depth?, limit? }`：每行一个条目，目录以 `/` 结尾，符号链接标 `[symlink]`，空目录为 `(空目录)`。
  - `tool-terminal`（`crates/tool-terminal/src/lib.rs:43`）：`terminal_exec { command, cwd?, timeout_ms? }`。输出第一行是状态头：`exit_code: N`（`process.rs:263`）、`terminated_by_signal: N`（`:271`）、`exit_code: unknown`，或 `timeout: 命令执行超时（超过 N ms），已终止进程树`（`lib.rs:204`）。之后可选 `stdout:` 段和 `stderr:` 段（`output.rs:213-224`），超限时末尾附 `[输出已截断：丢弃了 N 字节]`。
- 入参和出参在宿主侧已脱敏（敏感键的值为 `[REDACTED]`），前端拿到的是脱敏后的数据。
- 历史回放（`get_session_detail` 投影）和实时流（`applyStepEvent` 归并）都产出 `TraceToolCallDto`，并由同一个 `ToolRow` 渲染。
- [patterns.md](../design/patterns.md) 第 4 节规定：单行紧凑、不包外框卡片、不加阴影；失败时只有图标和报错行用 `text-danger`；展开块用 `bg-surface-subtle rounded-sm font-mono text-meta`，限高可滚动。[tokens.md](../design/tokens.md) 中没有 diff 增删专用的色值 Token。

## 范围
- 做：
  - 新增展示注册表 `src/features/chat/tool-presenters.tsx`：`presentTool(call: TraceToolCallDto): ToolPresentation`，返回 `{ icon, action, target, runningLabel, detail: ReactNode }`。按 `toolName` 精确匹配 5 个内置工具，其他名字一律走通用兜底。
  - `ToolRow` 和 `describeRunningAction` 改用注册表；删除 `toolIcon` 的正则猜测（兜底图标固定为 `Wrench`）。
  - 新增纯函数 `src/lib/line-diff.ts`（按行 LCS，不引入依赖），供 `file_edit` 使用。
  - 新增纯函数 `parseTerminalOutput(text): { status: { kind: "exit", code: number } | { kind: "signal", signal: number } | { kind: "timeout", ms: number } | { kind: "unknown" }, stdout?: string, stderr?: string, truncatedNotice?: string } | null`。解析失败返回 `null`，展示层回退为原文。
  - 展开区第一行用 `text-meta text-fg-secondary` 显示原始工具名（如 `terminal_exec`），保留调试和审计所需的信息。
- 不做：
  - 终端实时增量输出（由 [T-034](T-034-streaming-tool-output-ui.md) 在本任务的终端输出区上追加）。
  - 修改任何 Rust 侧工具输出格式、IPC DTO 或 Trace。
  - 新增 diff 增删色 Token（见“待澄清” Q1）。
  - 语法高亮；`file_read` 内容按扩展名着色。
  - M2 插件工具的声明式展示 Schema（插件工具在 M1 一律走兜底）。

## 行为规格
### 行内（折叠态）
| 工具 | 图标 | 动作 | 目标 | 运行态胶囊 |
|---|---|---|---|---|
| `file_read` | `FileText` | 读取 | `path`；有 `offset`/`limit` 时追加 ` · 第 A–B 行`（`B = offset + min(limit, 1000) - 1`，1000 为 `tool-fs` 的 `MAX_READ_LIMIT`（`crates/tool-fs/src/lib.rs:40`）；省略时用默认值 1 和 200） | `正在读取 <path>` |
| `file_write` | `FilePen` | 写入 | `path` | `正在写入 <path>` |
| `file_edit` | `FilePen` | 编辑 | `path`；`replace_all: true` 时追加 ` · 全部替换` | `正在编辑 <path>` |
| `file_list` | `FolderOpen` | 列出 | `path`；`"."` 显示为“工作区根目录” | `正在列出 <path 或 工作区根目录>` |
| `terminal_exec` | `Terminal` | 运行 | `command` 的第一行，多行命令追加 ` …`；有 `cwd` 时追加 ` · <cwd>` | `正在运行 <command 第一行>` |
| 其他 | `Wrench` | 原始 `toolName` | `describeToolTarget(arguments)`（现有规则） | `正在执行 <toolName> <target>`（现有格式，不变） |

- 给定入参缺少上表所需的字段，或字段类型不对（例如入参被脱敏成 `[REDACTED]` 字符串，或 `path` 不是字符串），那么动作不变、目标为空，不抛异常。
- 给定工具 `status` 为 `error`，那么现有规则不变：只有图标和说明行用 `text-danger`，说明行取出参第一行。`terminal_exec` 例外：说明行显示解析出的状态，如 `退出码 1`、`超时（30.0s）已终止`、`被信号 9 终止`，解析失败时回退为出参第一行。
- 给定 `status` 为 `cancelled`，那么 [T-026](T-026-tool-call-cancelled-status.md) 的行为不变：中性显示，说明行为“已中止”。
- 展开区的 `aria-label` 改为 `` `${action}${target ? " " + target : ""} 的详情` ``（如“运行 cargo test 的详情”）。

### 展开区（详情）
- `file_read`：直接显示出参文本（已带行号），等宽、限高可滚动；输出为空时显示“空文件”。不再重复显示入参 JSON。
- `file_write`：先显示出参一行（`已写入 N 字节到 P`），再显示入参 `content` 的前 40 行预览；超过 40 行时追加 `… 另有 N 行`。
- `file_edit`：显示 `old_string` → `new_string` 的按行差异。删除行前缀 `- `、用 `text-fg-secondary`；新增行前缀 `+ `、用 `text-fg`；上下文行前缀两个空格。之后显示出参一行。任一侧超过 400 行时不计算差异，改为“原文”“新文”两段。
- `file_list`：直接显示出参，等宽。
- `terminal_exec`：
  - 命令区：完整命令，等宽 `text-code`，带 `$ ` 前缀，可换行；
  - 状态行：`退出码 0`、`超时（30.0s）已终止`或`被信号 N 终止`，用 `text-meta`，失败时用 `text-danger`；
  - 输出区：`stdout` 和 `stderr` 按出参中的顺序显示，各自标注小标题，等宽、限高可滚动；截断提示放在末尾，用 `text-fg-secondary`；
  - `parseTerminalOutput` 返回 `null` 时，输出区显示原文。
- 其他工具：保持现有的“入参 JSON + 出参文本”两段。
- 运行中（`status: "running"`，还没有出参）：内置工具显示入参派生的部分（命令区、差异、写入预览），出参位置显示“执行中”。

### 历史与实时一致
- 给定同一调用，分别来自 `get_session_detail` 投影和实时 `applyStepEvent` 归并（`tool_call_started` 加 `tool_call_finished`），那么两者渲染出的行文字与展开区文字完全相同。

## 验收项
| id | 描述 | 检查命令 |
|---|---|---|
| A1 | `tool-presenters.test.tsx` 逐工具覆盖行内表格的每一行（含 `offset`/`limit` 派生行号及 `limit` 超过 1000 时按 1000 截取、`replace_all`、`file_list` 的 `"."`、多行命令和 `cwd`）、入参缺失或类型错误时不抛异常、未知工具兜底格式与现有格式完全一致 | `bun run test -- src/features/chat/tool-presenters.test.tsx` |
| A2 | `parseTerminalOutput` 单测：覆盖 `exit_code` 为 0 和非 0、`terminated_by_signal`、`exit_code: unknown`、`timeout`、只有 stdout、只有 stderr、两者都有、带截断提示、格式不符返回 `null` 共 10 种；样本文本逐字取自 `crates/tool-terminal/src/output.rs` 与 `process.rs` 的现有格式。`line-diff` 单测：覆盖纯新增、纯删除、混合修改、完全相同、超过 400 行时降级 | `bun run test -- src/features/chat src/lib` |
| A3 | `StepTimeline.test.tsx`：内置工具行显示中文动作、`terminal_exec` 报错时说明行为“退出码 1”且为 `text-danger`、`cancelled` 仍为中性；同一调用分别来自历史 DTO 和实时归并时，渲染文字相等。`ChatWorkspace.test.tsx`、`App.test.tsx` 的既有断言（用的都是 `read_file`、`run_cmd` 等未知工具名）继续通过；其中依赖展开区名称的断言（`StepTimeline.test.tsx:117,128,274,297,322`、`App.test.tsx:1411`）按新命名等量替换，断言总数不净减 | `bun run test && python harness/bin/hx.py check tests` |
| A4 | E2E：`e2e/step-timeline.spec.ts` 新增内置工具场景（`file_edit` 差异、`terminal_exec` 非 0 退出码）；既有场景依赖展开区名称的断言（`:140`、`:227`）等量替换 | `bun run test:e2e` |
| A5 | 全量门禁 | `bun run lint && bun run typecheck && bun run build && python harness/bin/hx.py check slop && python harness/bin/hx.py check tests && python harness/bin/hx.py check docs` |
| A6 | 内置浏览器亮/暗双模式截图（`t032-{edit-diff,terminal-error}-{light,dark}.png`），逐条核对 [anti-patterns.md](../design/anti-patterns.md) 第 2 节（重点：展开区不加卡片外框、差异视图不刷彩色底）；样式只用 [tokens.md](../design/tokens.md) 语义类，`design-guard` 零未豁免报错 | A4 的 Playwright 用例输出截图并人工核对 |

## 设计要点
- 纯前端任务，不改 IPC 和 Rust。注册表按工具名精确匹配，不再用正则猜测：插件工具即使名字里带 `read`，也不应该被当成文件工具展示。
- 终端输出依赖 `tool-terminal` 的文本格式。解析失败时一律回退为原文，避免格式变化后界面报错。T-033 不改这一格式（[ADR-0015](../architecture/adr/0015-streaming-tool-output-channel.md) 第 4 节）。
- `file_edit` 差异来自入参而不是磁盘，展示的是“模型要求的替换”，不是文件的真实前后对比。`replace_all` 的多处命中只展示一次片段差异，命中数取自出参。
- 测试只能加强：A3、A4 列出的展开区名称断言属于等量替换，每条原断言都要有对应的新名称断言。
- 涉及文件：`src/features/chat/{tool-presenters.tsx,tool-presenters.test.tsx,StepTimeline.tsx,StepTimeline.test.tsx,trace-steps.ts,trace-steps.test.ts}`、`src/lib/{line-diff.ts,line-diff.test.ts}`、`src/app/App.test.tsx`、`e2e/step-timeline.spec.ts`、`e2e/tauri-mock.ts`。预计 diff 约 400 行；如果超出，拆出 `line-diff` 和 `parseTerminalOutput` 两个纯函数先合并。

## 待澄清
2026-12-04 人类确认：以下各项全部采纳推荐默认值，已写进行为规格。
- Q1 差异视图是否新增增删色 Token（如 `--diff-add-soft` / `--diff-del-soft`，需要同步 tokens.md 并补亮/暗对比度测试）？推荐**不新增**：用 `+`/`-` 前缀加 `text-fg`/`text-fg-secondary` 区分，保持灰阶克制（anti-patterns 第 2 节“色彩过载”）。如果冒烟时发现差异难以分辨，另立 Token 任务。
- Q2 `file_write` 预览行数：推荐 40 行。更长的内容在时间轴里没有审阅价值，完整内容可以直接打开文件查看。
