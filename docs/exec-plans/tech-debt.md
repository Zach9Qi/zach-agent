---
status: active
updated: 2026-12-10
---

# 技术债

每条写清：问题、位置、影响、建议的处理方式。处理完删掉该行，并在提交信息里引用。

| 编号 | 问题 | 位置 | 影响 | 建议 |
|---|---|---|---|---|
| D-001 | e2e 只覆盖 Vite dev server，没有驱动真实 Tauri 窗口 | e2e/ | IPC 权限配置错误在 e2e 里发现不了 | 引入 tauri-driver + WebdriverIO，Windows 先行 |
| D-002 | T-002 复审遗留：`src/main.tsx -> test-support`、`app -> main.tsx` 两条违规边的报错提示插值为空（Rust 词法器 `r"..."` 与 `'\''` 已于 M2 前收尾修复） | `eslint.config.js` 的 `ENTRY` 规则 | 不影响拦截，但两条违规边的提示文案主/宾语为空 | 补失败样例后完善 `eslint.config.js` 提示文案 |
| D-005 | 三协议模型适配器的集成测试头部仍各自复制 `MemoryCredentials` 与本地 TCP/HTTP Mock 服务器样板（`src-tauri/tests/` 与 `crates/agent-runtime/tests/` 已由 T-078 收口） | `crates/provider-{anthropic,openai-chat,openai-responses}/tests/{http_stream,list_models}.rs` | 新增协议或修改测试夹具时需三处同步 | 抽取共享 HTTP Mock 夹具至内部测试辅助模块，消除三协议测试重复 |
| D-006 | PowerShell 环境下高危基线与自定义 `Deny`/`Ask` `commandPattern` 规则仍按 POSIX 词法拆分语句（见 [ADR-0022](../architecture/adr/0022-terminal-shell-selection-and-syntax-scoped-approval.md) 后果） | `crates/command-guard/` | PowerShell 特有分隔或反引号转义写法可能绕过基于 POSIX 拆分的高危基线或自定义命令匹配规则（会话与 `Allow` 规则已由白名单兜底） | 择机独立立项实现 PowerShell 专用词法器，按 PowerShell 真实语义拆分语句与参数 |
