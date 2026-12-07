---
status: doing
updated: 2026-12-07
task: T-054
---

# T-054 Anthropic Messages 请求开启提示缓存

## 目标
Anthropic 官方协议的多步对话能真正命中提示缓存：每步读到上一步写入的前缀，上下文裁剪移除旧轮次后工具定义与系统提示仍能命中。

## 范围
- 做：
  - `crates/provider-anthropic/src/encode.rs` 的 `encode_request` 在请求体顶层固定输出 `"cache_control": {"type": "ephemeral"}`（官方自动缓存：断点落在最后一个可缓存块并随对话前移，不可缓存的末块由服务端自动向前回退）。
  - 额外打 1 个稳定断点覆盖前缀中不随裁剪变化的部分：
    - `system` 非空时改用数组形式 `[{"type": "text", "text": ..., "cache_control": {"type": "ephemeral"}}]`（断点覆盖 `tools` + `system`）；
    - `system` 为空或缺省且 `tools` 非空时，在最后一个工具定义上加 `cache_control`；
    - 两者皆无时不加稳定断点。
  - 单测锁定上述三种形态与断点总数 ≤ 2；`tests/http_stream.rs` 锁定真实发出的请求体包含顶层 `cache_control` 与数组形式 `system`。
- 不做：
  - OpenAI Chat / Responses 协议改动（官方自动缓存，无需标记）；`prompt_cache_key` 留待后续。
  - 1 小时 TTL、可配置开关、价格系数与节省估算。
  - 前端命中率展示（见 T-055）。
  - 改动 IR、`ModelRequest`、IPC、SQLite Schema。

## 行为规格
- 给定任意合法 `ModelRequest`，当编码为 Anthropic 请求体时，那么顶层 `cache_control` 恒为 `{"type": "ephemeral"}`。
- 给定 `system` 为非空字符串，当编码时，那么 `system` 为单元素数组，元素为 `{"type": "text", "text": <原文>, "cache_control": {"type": "ephemeral"}}`，且任何工具定义都不带 `cache_control`。
- 给定 `system` 为空串或 `None` 且有 N（≥ 1）个工具，当编码时，那么请求体不含 `system`，仅第 N 个工具带 `cache_control: {"type": "ephemeral"}`，前 N-1 个工具不带。
- 给定 `system` 为空且无工具，当编码时，那么请求体仅有顶层 `cache_control` 一个断点，不出现 `system` 与 `tools` 字段。
- 给定任意请求，那么显式断点（`system` 块与工具定义上的 `cache_control`）至多 1 个，加上顶层自动断点合计不超过官方上限 4。
- 消息内容块（`text` / `tool_use` / `tool_result` / `thinking` / `redacted_thinking` / `image`）一律不带 `cache_control`，由顶层自动缓存决定消息侧断点位置。

## 验收项
| id | 描述 | 检查命令 |
|---|---|---|
| A1 | `encode.rs` 单测覆盖顶层自动缓存、`system` 数组断点、无 `system` 时末工具断点、无 `system` 无工具时仅顶层断点、消息块零 `cache_control` | `cargo test -p provider-anthropic` |
| A2 | `http_stream.rs` 断言 mock 服务端收到的请求体含顶层 `cache_control` 与数组形式 `system` | `cargo test -p provider-anthropic --test http_stream` |
| A3 | 全工作区门禁全绿 | `python harness/bin/hx.py gate` |

## 设计要点
- 依据官方文档（platform.claude.com `build-with-claude/prompt-caching`，2026-12-07 查阅）：前缀顺序为 `tools` → `system` → `messages`；最多 4 个断点，顶层自动缓存占 1 个；每个断点向前回看至多 20 个位置（连续 `tool_use` 或连续 `tool_result` 计为 1 个位置），单步新增块数远小于该窗口，因此相邻步能命中；`thinking` 块与空文本块不能直接加 `cache_control`，交给顶层自动缓存回退处理，避免手工选择消息断点；默认 TTL 5 分钟，命中即免费续期。
- 低于模型最小可缓存长度（按模型 512 / 1,024 / 2,048 / 4,096 tokens）的前缀服务端静默不缓存且不报错，因此短会话出现 0 命中属正常。
- 上下文预算裁剪（`crates/context-budget/src/prune/`）从头部移除旧轮次后消息侧前缀改变，稳定断点保证 `tools` + `system` 仍可命中；修改工具定义会使全部前缀失效。
- 顶层 `cache_control` 在 Amazon Bedrock 上返回 400；本项目 Anthropic 协议面向官方端点（人类 2026-12-07 确认只用官方协议），不做网关兼容分支。
- 用量口径不变：`sse.rs` 已把 `cache_read_input_tokens` 与 `cache_creation_input_tokens` 加回 `input_tokens` 得到总上行。
- 风险 `medium`：单个 provider 的请求编码改动，零 IR / IPC / Schema 改动。

## 待澄清
（无；人类已于 2026-12-07 确认先做 Anthropic 缓存标记与单会话单步命中率，只按官方协议字段实现。）
