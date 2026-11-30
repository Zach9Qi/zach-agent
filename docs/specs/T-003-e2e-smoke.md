---
status: active
updated: 2026-11-30
task: T-003
---

# T-003 端到端冒烟测试

## 目标
CI 每次都真正把前端界面跑起来验证关键渲染路径，拦截单测发现不了的样式挂载断裂与白屏问题。

## 范围
- **做**：Playwright 针对 Vite dev server 的冒烟路径（打开主窗口 → 看到应用骨架与版本号文本）；Tauri `invoke` 使用测试替身；失败时保存截图和 trace 到 `test-results/`；`package.json` 增加 `test:e2e` 脚本（由 `bun run test:e2e` 执行）。
- **不做**：驱动真实原生 Tauri WebView 窗口（`tauri-driver`），留作后续任务并在 [tech-debt.md](../exec-plans/tech-debt.md) 登记；不改动 `src/app/App.tsx` 当前单栏骨架，双栏布局留给 M1 对应 UI 任务落地并同步扩充断言。

## 行为规格
- 给定应用前端启动，当打开首页，那么 5 秒内渲染出应用骨架（自绘标题栏、主内容区与应用标题）与版本号文本，且样式正确挂载、无未捕获异常。
- 给定 `app_info` invoke 返回错误，那么页面展示可识别的错误提示且不崩溃。

## 验收项
| id | 描述 | 检查命令 |
|---|---|---|
| A1 | bun run test:e2e 启动前端并完成一条用户路径，失败时保存截图 | `bun run test:e2e` |

## 待澄清
（无）
