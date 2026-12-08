---
status: done
updated: 2026-12-08
task: T-066
---

# T-066 厂商图标换用构建期内联的官方彩色 logo

## 目标
模型广场、服务商对话框与模型切换浮层里的内置服务商显示厂商真实的彩色 logo，取代手绘单色几何图形。亮色、暗色模式下都看得清。

## 范围
- 做：
  - 引入 `unplugin-icons`，加上 `@iconify-json/logos`、`@iconify-json/thesvg-color`，并以 `@svgr/core`、`@svgr/plugin-jsx` 作为 React 编译器。构建期按需内联成 `~icons/<集合>/<图标>` 组件，不用运行时联网的 `@iconify/react`。
  - `src/lib/ui/provider-icon.tsx` 改为映射表：Anthropic `logos:anthropic-icon`、OpenAI `logos:openai-icon`、DeepSeek `logos:deepseek-icon`、OpenRouter `logos:openrouter-icon`、Moonshot `logos:kimi-icon-clean`、DashScope `logos:qwen-icon`、智谱 `thesvg-color:zhipu`，`custom` 保留 lucide `Server`。
  - 近黑 logo 的暗色处理：Anthropic、OpenAI 同时渲染亮色版与官方反白版（`thesvg-color:anthropic-dark`、`thesvg-color:openai-legacy-dark`），由 `src/styles.css` 按主题条件切 `display`。
  - `docs/design/patterns.md` 第 8 节、ADR-0006、`anti-patterns.md` 第 1 节、`docs/design/README.md`：写明品牌彩色只用于厂商标识。
  - `design-guard`：拦截 `~icons/*` / `virtual:icons/*` 中的 AI 俗套图标（厂商原语里同样拦）；`provider-icon.tsx` 之外禁止引入 `~icons/*`。
  - `provider-icon.test.tsx` 把“不含硬编码色值”的断言改为：品牌 logo 由构建期内联、保留品牌色、近黑标识带亮暗变体；`custom` 仍不含硬编码色值。
- 不做：常规交互图标迁移到 Iconify（继续用 `lucide-react`）；调用方（`ModelSwitcher` 等）的布局调整。

## 行为规格
- 给定任一内置服务商预设，那么 `ProviderIcon` 渲染 `aria-hidden`、宽高等于 `size` 的内联 SVG。图形来自本地图标集，不含 `<image>`，也不引用远程 URL。
- 给定 Anthropic 或 OpenAI，那么同时输出 `data-logo-variant="light"` 与 `"dark"` 两个 SVG。亮色主题（含跟随系统且系统为亮色）只显示 light，暗色主题（强制暗色，或跟随系统且系统为暗色）只显示 dark。
- 给定 `custom`，那么渲染 lucide `Server`，不含硬编码色值。
- 当任意文件从 `~icons/*` 引入俗套图标（剥掉 `-fill`、`-outline`、`-2` 等风格后缀后，名字是 sparkle(s) / stars / wand / bot / robot / brain-circuit / rocket / flame / auto-awesome 等），那么 `design-guard` 报错。`bot-message-square` 这类中性图标不报。
- 当 `src/lib/ui/provider-icon.tsx` 之外的文件引入 `~icons/*`，那么 `design-guard` 报错并指向 `ProviderIcon` 与 `lucide-react`。

## 验收项
| id | 描述 | 检查命令 |
|---|---|---|
| A1 | 品牌 logo 内联、亮暗变体与 custom 中性图标 | `bunx vitest run src/lib/ui/provider-icon.test.tsx` |
| A2 | `design-guard` 的 `~icons` 俗套图标与品牌收口正反样例，真实源码零报错 | `bunx vitest run src/test/design-guard.test.ts` |
| A3 | 亮/暗双模式下每个厂商只显示一个 logo，近黑标识显示对应变体；截图核验 | `E2E_SCREENSHOTS=1 bunx playwright test e2e/settings-providers-policy.spec.ts -g T-060` |
| A4 | 全量门禁 | `python harness/bin/hx.py gate` |

## 设计要点
- Kimi 选 `logos:kimi-icon-clean`：`logos:kimi-icon` 带噪点纹理，单个图标超过 600KB。
- 亮暗切换只改 `display`，不新增色值 Token。CSS 选择器与主题块同一组判定条件，放在 `src/styles.css` 末尾，不影响 `design-tokens.test.ts` 对主题块的解析。
- 其余 logo 自带品牌色（蓝、紫），亮暗画布都可辨认，不加底板。Kimi 的近黑方形底在暗色下边缘不明显，但白色 K 与蓝点清晰，保持官方原样。
- 常规图标没有一起迁到 `@iconify-json/lucide`：`lucide-react` 已在全站使用，组件支持 `size` / `strokeWidth` 等属性，全站默认 `strokeWidth={1.6}`；`design-guard` 的俗套图标规则也基于 `lucide-react` 的导入形态。

## 待澄清
无。
