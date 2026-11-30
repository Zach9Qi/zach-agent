---
status: draft
updated: 2026-11-30
task: T-004
---

# T-004 语义 Token 真相源与对比度测试

## 目标
在 M1 业务界面开工前，把 [docs/design/tokens.md](../design/tokens.md) 的语义 Token 铸进 `src/styles.css`，清空 Tailwind 默认视觉命名空间，并用结构测试锁住亮/暗配对与对比度矩阵，让默认调色盘、圆角、字号、阴影、模糊与动画类在编译期失效。

## 范围
- **做**：
  - 升级 `src/styles.css` 为 tokens.md 的完整真相源：
    - `@theme` 开头把 tokens.md 第 0 节列出的 10 个命名空间声明为 `initial`；
    - 配齐第 2 节全部颜色、第 3 节六档字号（含 `--line-height`、`--letter-spacing`、`--font-weight` 子属性）、4 档圆角、2 档阴影、`--ease-apple`、`--animate-breathe` 与 `breathe` 关键帧；
    - 按第 1 节写主题选择器：`:root` 亮色、`@media (prefers-color-scheme: dark) { :root:not([data-theme="light"]) }` 与 `:root[data-theme="dark"]` 暗色，以及对应 `color-scheme`；
    - `.surface-glass` 工具类，`prefers-reduced-motion` 降级（过渡 `0.01ms`、`animate-breathe` 停止）。
  - 迁移现有 M0 组件（`src/lib/ui/button.tsx`、`src/features/window-chrome/TitleBar.tsx`、`src/features/app-info/AppInfoPanel.tsx`、`src/app/App.tsx`）。清空命名空间后 `text-sm`、`text-xs`、`text-2xl` 不再生成 CSS，`rounded-md`、`rounded-lg` 会改值，`hover:text-white` 失效，必须在同一 PR 内按用途换成 `text-ui`、`text-meta`、`text-title`、`rounded-sm`、`hover:text-on-danger`、`bg-surface-canvas` 等语义类。
  - 新增结构测试 `src/test/design-tokens.test.ts`（解析 `src/styles.css` 文本，不依赖浏览器渲染）：
    - `@theme` 中 10 个 `initial` 声明齐全；
    - 亮色键集合、媒体查询暗色键集合、属性暗色键集合三者一致，两份暗色值逐项相同；
    - 按 tokens.md 2.1 节配对矩阵逐项计算对比度：半透明值先按普通 alpha 混合合成到指定表面，再按 WCAG 2.x 相对亮度公式计算，亮、暗各一遍。
- **不做**：
  - 不写防 AI 味 ESLint 门禁与子代理接入（[T-005](T-005-ui-design-guard.md)）；
  - 不写开发态视觉样板页（[T-006](T-006-design-specimen.md)）；
  - 不实现 M1 双栏业务界面、Rust 原生 `Overlay` 窗口切换，不引入 `lucide-react` / `motion`；
  - 不改变默认 `/` 页面的业务内容与 `e2e/smoke.spec.ts` 行为（视觉色阶随新 Token 变化属预期）。

## 行为规格
- 给定 `src/styles.css`，当运行 `src/test/design-tokens.test.ts`，那么 10 个命名空间的 `initial` 声明齐全，三组变量键集合一致，两份暗色值相同。
- 给定 tokens.md 2.1 节的配对矩阵，当测试计算每一行的对比度，那么文字配对全部 ≥ 4.5:1，`accent` 非文字配对全部 ≥ 3:1；任一 Token 改值导致不达标时，测试失败并在信息中写出前景、底、主题与实测值。
- 给定从 `src/styles.css` 删掉任一 `initial` 声明或任一暗色变量，当运行测试，那么失败。
- 给定 `html` 元素设置 `data-theme="dark"` 或 `data-theme="light"`，当在开发服务器中渲染 `/`，那么主题按显式属性生效并覆盖系统偏好。
- 给定迁移后的 M0 组件，当运行生产构建，那么类名全部来自语义 Token，不含已清空命名空间的默认类。

## 验收项
| id | 描述 | 检查命令 |
|---|---|---|
| A1 | 语义 Token 落地、M0 组件迁移后前端构建与 E2E 冒烟通过 | `bun run build && bun run test:e2e` |
| A2 | 结构测试锁住命名空间清空、亮/暗配对与对比度矩阵 | `bun run test` |
| A3 | lint、slop 与文档检查全绿 | `bun run lint && python harness/bin/hx.py check slop --all && python harness/bin/hx.py check docs` |
| A4 | 内置浏览器在 `/` 上分别设置 `data-theme="light"` / `"dark"`，截图确认两套色阶生效且 M0 页面无样式缺失 | 先起 `bun run dev`，内置浏览器打开 `http://127.0.0.1:1420/` |

## 设计要点
- 设计依据：[tokens.md](../design/tokens.md)、[ADR-0006](../architecture/adr/0006-ui-design-system-and-harness.md)。
- 测试沿用 `src/test/layering.test.ts` 的做法：放在 `src/test/` 测试基础设施层，用 `// @vitest-environment node` 读取文件，不影响 [overview.md](../architecture/overview.md) 的 5 层单向依赖规则。
- TDD 顺序：先写测试并对当前 `src/styles.css` 跑一次，确认因缺少 `initial` 声明与新 Token 而失败，再改样式。
- 配对矩阵在测试里写成数据表，与 tokens.md 2.1 节逐行对应，便于审查两者是否一致。

## 待澄清
（无）
