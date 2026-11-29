---
status: active
updated: 2026-11-29
task: T-003
---

# T-003 端到端冒烟测试

## 目标
每次 `hx verify --full` 都真正把界面跑起来看一眼。界面断裂这类单测和 curl 发现不了的问题由这里拦住。

## 范围
- 做：Playwright 针对 Vite dev server 的冒烟路径（打开主窗口 → 看到版本号）；Tauri invoke 用测试替身；失败时把截图和 trace 存到 test-results/；package.json 增加 `test:e2e`。
- 不做：驱动真实 Tauri 窗口（tauri-driver），留作后续任务并在 tech-debt.md 登记。

## 行为规格
- 给定应用启动，当打开首页，那么 5 秒内出现版本号文本。
- 给定 invoke 返回错误，那么页面显示错误提示。

## 验收项
见 tasks.json 中 T-003 的 acceptance。

## 待澄清
（无）
