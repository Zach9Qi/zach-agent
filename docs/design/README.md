---
status: active
updated: 2026-12-08
---

# UI 设计系统：静谧精密（Quiet Precision）

`zach-agent` 的所有前端界面遵循同一视觉基线：**以 macOS 原生生产力工具（Notes、Finder、System Settings）为骨架，采用苹果官网的中性灰阶与呼吸留白**。界面为 8 小时高强度文字、代码与多步工具执行服务，任何不能传递信息或确立层次的装饰都必须删掉。

## 五条设计铁律

1. **内容退前，容器退后**：90% 以上视口保持纯中性灰阶。助手回复零气泡、零边框、零机器人头像；禁止卡片套卡片与装饰渐变。
2. **色彩只承载信号**：主动作按钮采用高对比中性墨色（亮 `#1D1D1F` / 暗 `#F5F5F7`）；Apple Blue 严格限定于键盘焦点环、开关激活态、链接与文本选区；成功态保持中性灰克制，仅**流内审批（琥珀）**与**危险/报错（Apple HIG 可访问红）**显色。
3. **尊重原生桌面语法**：无边框窗口从 `y = 0` 垂直分栏、左栏通顶。macOS 启用原生 `Overlay` 红黄绿交通灯嵌在左栏左上，Windows 在右栏右上自绘极简控件，浏览器预览自动隐藏窗口按钮。左栏保持实体中性灰阶，微磨砂仅限应用内“内容滚过”浮层。
4. **离散公差标尺**：全应用严守 14px 正文 / 13px 控件 / 12px 元信息的桌面原生密度（`text-body` / `text-ui` / `text-meta`）、4 档语义圆角（6 / 8 / 12 / 16px）、最多 2 档悬浮阴影、统一 `lucide-react` 线性图标（`strokeWidth={1.6}`，品牌彩色仅限厂商标识）与 140–180ms 无过冲阻尼动效。
5. **单一真相源与机械拦截**：所有颜色、字号、阴影、圆角与动效变量只定义在 `src/styles.css`，Tailwind 对应的默认命名空间全部清空。组件严禁写散装 Tailwind 调色盘、视觉任意值括号（颜色、圆角、字号、阴影、模糊、动画）、渐变与俗套 AI 图标，由 UI Harness 在编译期与提交前拦截。

## 规范目录

| 文档 | 内容 | 何时查阅 |
|---|---|---|
| [语义 Token 规范](tokens.md) | 清空的 Tailwind 命名空间、亮/暗双色阶精确值、对比度配对矩阵与有意取舍、排版、圆角、2 档阴影与动效变量 | 新增或调整样式、扩展 `src/styles.css` |
| [核心界面原型与组件模式](patterns.md) | 通顶双栏、会话列表、对话流、发丝线时间轴、审批卡、输入舱、设置面板 | 编写任何页面或交互组件前 |
| [视觉去 AI 味黑名单](anti-patterns.md) | 机械门禁拦截清单、审查视觉反模式与 `design-waiver` 豁免规则 | 写 TSX 前、静态审查与内置浏览器验收 |

## 关联文档

- 技术与门禁架构决策：[ADR-0006 苹果风设计系统与防 AI 味 UI Harness](../architecture/adr/0006-ui-design-system-and-harness.md)
- 基线落地规格：[T-004 语义 Token 真相源与对比度测试](../specs/T-004-ui-design-system.md)、[T-005 防 AI 味 UI 门禁](../specs/T-005-ui-design-guard.md)、[T-006 开发态 Design Specimen 视觉样板页](../specs/T-006-design-specimen.md)
- 文案与代码去 AI 腔：[anti-slop.md](../quality/anti-slop.md)
- 产品范围与平台约束：[vision.md](../product/vision.md)
