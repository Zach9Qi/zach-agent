---
status: active
updated: 2026-12-08
---

# 技术债

每条写清：问题、位置、影响、建议的处理方式。处理完删掉该行，并在提交信息里引用。

| 编号 | 问题 | 位置 | 影响 | 建议 |
|---|---|---|---|---|
| D-001 | e2e 只覆盖 Vite dev server，没有驱动真实 Tauri 窗口 | e2e/ | IPC 权限配置错误在 e2e 里发现不了 | 引入 tauri-driver + WebdriverIO，Windows 先行 |
| D-002 | T-002 复审遗留 2 个 minor：`code_only` 不识别 `r"..."` 原始字符串与 `'\''` 字符字面量；`src/main.tsx -> test-support`、`app -> main.tsx` 两条违规边的报错提示插值为空 | crates/agent-core/tests/layering.rs、src-tauri/tests/layering.rs 的 `code_only`；eslint.config.js 的 ENTRY 规则 | 不影响拦截，误报/漏报边界与提示文案不完整 | 各补一条失败样例后修复 |
| D-004 | 前端/E2E 存量测试存在 3–4 层重复覆盖与锁死 Tailwind 类名/静态文案及开发态样板页用例 | `src/features/chat/`、`src/lib/ui/*.test.tsx`、`src/features/design-specimen/`、`e2e/*.spec.ts` | 调整 UI 样式或默认配置时易触发大面积脆弱单测返工 | 遵循 [testing-strategy.md](../quality/testing-strategy.md)，后续改到对应模块时顺手精简或择机单开清理 PR |
| D-005 | Rust 7 份 `layering.rs`（约 4,434 行）各自复制依赖解析与去注释词法器，且 `src-tauri/tests/` 与三协议测试头部重复编写 HTTP/SSE/Mock 夹具 | `crates/*/tests/layering.rs`、`src-tauri/tests/{layering,providers_and_policy,chat_bridge,approval_workspace}.rs`、`crates/provider-*/tests/*` | 测试代码体量偏大（`src-tauri` 测试/生产行比达 3.35x），新加命令或插件时样板成本高 | 择机抽内部公共测试夹具，并将 7 份 `layering.rs` 收口为单一 workspace 依赖边界守卫 |
