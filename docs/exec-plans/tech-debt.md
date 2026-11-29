---
status: active
updated: 2026-11-29
---

# 技术债

每条写清：问题、位置、影响、建议的处理方式。处理完删掉该行，并在提交信息里引用。

| 编号 | 问题 | 位置 | 影响 | 建议 |
|---|---|---|---|---|
| D-001 | e2e 只覆盖 Vite dev server，没有驱动真实 Tauri 窗口 | e2e/（T-003 之后） | IPC 权限配置错误在 e2e 里发现不了 | 引入 tauri-driver + WebdriverIO，Windows 先行 |
