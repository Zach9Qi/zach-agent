---
status: active
updated: 2026-11-30
---

# 技术债

每条写清：问题、位置、影响、建议的处理方式。处理完删掉该行，并在提交信息里引用。

| 编号 | 问题 | 位置 | 影响 | 建议 |
|---|---|---|---|---|
| D-001 | e2e 只覆盖 Vite dev server，没有驱动真实 Tauri 窗口 | e2e/（T-003 之后） | IPC 权限配置错误在 e2e 里发现不了 | 引入 tauri-driver + WebdriverIO，Windows 先行 |
| D-002 | T-002 复审遗留 2 个 minor：`code_only` 不识别 `r"..."` 原始字符串与 `'\''` 字符字面量；`src/main.tsx -> test-support`、`app -> main.tsx` 两条违规边的报错提示插值为空 | crates/agent-core/tests/layering.rs、src-tauri/tests/layering.rs 的 `code_only`；eslint.config.js 的 ENTRY 规则 | 不影响拦截，误报/漏报边界与提示文案不完整 | 各补一条失败样例后修复 |
