---
status: draft
updated: 2026-11-30
task: T-005
---

# T-005 防 AI 味 UI 门禁 design-guard

## 目标
用本地 ESLint 规则 `design-guard` 在提交前拦截 [anti-patterns.md](../design/anti-patterns.md) 第 1 节的全部视觉禁止模式，并把设计规范接入子代理与 spec 模板，让编译期管不到的任意值括号、渐变、俗套图标与内联视觉样式无法进入主干。

## 范围
- **做**：
  - 新增 `harness/eslint/design-guard.js`，在 `eslint.config.js` 中对 `src/**/*.{ts,tsx}` 以 `error` 级别启用。规则检查：
    - 全部字符串与模板字面量中的类名 token（含 `hover:`、`dark:` 等变体前缀与 `/50` 透明度后缀）：散装调色板、视觉任意值括号、渐变、超标阴影、裸模糊、`animate-breathe` 以外的动画、带透明度的焦点指示；
    - JSX 属性 `fill` / `stroke` 的硬编码色值；
    - 来自 `lucide-react` 的俗套图标：命名导入按 `^(Lucide)?(Sparkles?|Wand2?|Bot|BrainCircuit|Rocket|Flame)(Icon)?$` 匹配，另拦深路径 `lucide-react/icons/<名>` 与 `DynamicIcon` 的字面量 `name`；
    - `style` 属性：只放行字面量对象中的白名单键与 `--*` CSS 变量，其余键与非字面量对象报错；
    - 界面文案中的 Emoji；
    - `design-waiver: <原因>` 行尾或上一行注释豁免同一行的违规，冒号后无原因时额外报错。
  - 报错信息写出替代的语义类或指向 `docs/design/anti-patterns.md` 对应行。
  - 新增 `src/test/design-guard.test.ts`：沿用 `src/test/layering.test.ts` 的方式，用真实 `eslint.config.js` 对内存中的违规片段调用 `lintText`，正反样例覆盖每一类禁止模式、别名与深路径、`variants` 对象中的类名、布局括号放行、`design-waiver` 有/无原因。`eslint.config.js` 只对这一个测试文件关闭 `design-guard` 并写明原因。
  - 更新 `harness/agents/planner.md`、`reviewer.md`、`evaluator.md` 与 `harness/templates/spec.md`：UI 任务引用 `docs/design/`，验收必须含内置浏览器亮/暗双模式截图与 anti-patterns.md 第 2 节核对；运行 `python harness/bin/hx.py sync-agents` 同步双端配置。
  - 验收通过后将 [ADR-0006](../architecture/adr/0006-ui-design-system-and-harness.md) 状态改为 `accepted`。
- **不做**：
  - 不改 `harness/policy.json` 与 `hx check slop`（视觉规则只走 ESLint）；
  - 不改 `src/styles.css` 的 Token 值（[T-004](T-004-ui-design-system.md) 已落地）；
  - 不写样板页（[T-006](T-006-design-specimen.md)），不引入 `lucide-react` 运行时依赖（规则按 import 来源字符串判断，不需要安装包）。

## 行为规格
- 给定 `src/` 下 TSX 片段写入 `bg-blue-500`、`hover:text-white`、`bg-[#123456]`、`rounded-[14px]`、`text-[13px]`、`bg-gradient-to-r`、`shadow-xl`、`drop-shadow-lg`、`backdrop-blur-lg`、`animate-spin`、`ring-accent/35`、`fill="#0071e3"` 或 `style={{ color: "#fff" }}`，当运行 `bun run lint`，那么报 `design-guard` 错误并给出替代写法。
- 给定 `import { Sparkles } from "lucide-react"`、`import { SparklesIcon } from "lucide-react"`、`import { LucideBot } from "lucide-react"` 或 `import Sparkles from "lucide-react/icons/sparkles"`，当运行 lint，那么全部报错；`import { Terminal } from "lucide-react"` 不报错。
- 给定 `const variants = { danger: "hover:bg-red-500" }` 这类不在 `className` 上的字符串，当运行 lint，那么同样报错。
- 给定 `max-w-[740px]`、`grid-cols-[1fr_auto]`、`animate-breathe`、`ring-accent`、`style={{ width: 248, "--x": "1px" }}`，当运行 lint，那么不报错。
- 给定违规行尾附带 `// design-waiver: 展示原始色卡`，当运行 lint，那么该行放行；只写 `// design-waiver` 或 `// design-waiver:` 时仍报错。
- 给定当前 `src/` 全部源码（T-004 迁移后），当运行 lint，那么零 `design-guard` 报错、零豁免。
- 给定更新后的 `harness/agents/*.md`，当运行 `python harness/bin/hx.py sync-agents --check`，那么返回 0。

## 验收项
| id | 描述 | 检查命令 |
|---|---|---|
| A1 | 正反样例锁住每一类禁止模式、别名、深路径与豁免规则 | `bun run test` |
| A2 | 现有源码零违规，lint 与 slop 全绿，构建与冒烟不回归 | `bun run lint && python harness/bin/hx.py check slop --all && bun run build && bun run test:e2e` |
| A3 | 子代理与模板同步一致，harness 自测与文档检查通过 | `python harness/bin/hx.py sync-agents --check && python -m unittest discover -s harness/tests -q && python harness/bin/hx.py check docs` |

## 设计要点
- 选 ESLint 而不是 `harness/policy.json` 的理由见 ADR-0006：需要语法树区分 import 来源、校验 `style` 键并读取注释。
- 第一层（T-004 的命名空间清空）已让默认类不生成 CSS；本规则的价值是提交前报错指路，并覆盖编译期管不到的括号、渐变、图标与内联样式。误报优先于漏报处理：发现误报时收窄匹配并补反例，不靠 `design-waiver` 绕过。
- 调色板黑名单取 Tailwind 当前版本的默认色族加 `white`、`black`，从 `node_modules/tailwindcss/theme.css` 读取色族名，避免硬编码数量；升级 Tailwind 后由测试暴露新增色族。
- 风险标 medium：自维护 ESLint 规则需覆盖多种 AST 形态，按 [planner.md](../../harness/agents/planner.md) 约 400 行 diff 上限估算已接近上限。

## 待澄清
（无）
