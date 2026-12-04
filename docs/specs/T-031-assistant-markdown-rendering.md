---
status: todo
updated: 2026-12-04
task: T-031
---

# T-031 助手消息 Markdown 渲染与外链安全打开

## 目标
助手回复里的标题、列表、GFM 表格、任务列表、引用、行内代码和代码块按纸面排版显示，代码块可一键复制，链接在系统浏览器中打开；流式输出中途不出现报错，也不会大幅跳版。

## 背景与现状
- 助手正文和用户消息都用 `src/features/chat/ChatWorkspace.tsx:56` 的 `renderParagraphs` 渲染：按空行分段，单换行插 `<br>`，不认识任何 Markdown 语法（用户消息在 `:326`，助手正文在 `:361`）。
- [patterns.md](../design/patterns.md) 第 3 节已规定 Markdown 纸面排版和代码块样式（`bg-surface-subtle border border-hairline rounded-md font-mono text-code`，右上角放安静的复制按钮）。[T-013](T-013-minimal-chat-workbench-ui.md) 第 32 行明确把“完整 Markdown AST 与语法高亮”延后，之后没有任务承接。
- `package.json` 没有任何 Markdown 依赖。
- `src-tauri/capabilities/default.json` 只授予窗口控制、`dialog:allow-open` 和 18 项应用命令，没有打开外部链接的权限。`src-tauri/tests/config_contract.rs:38` 的 `EXPECTED_PLUGIN_PERMISSIONS` 锁定为 `["dialog:allow-open"]`。主窗口在 `src-tauri/src/lib.rs:73` `build_main_window` 中构建，未设置导航拦截。WebView 内点击 `<a href>` 会把整个应用页面导航走。

## 范围
- 做：
  - 新增依赖 `react-markdown` 与 `remark-gfm`（选型见设计要点，可在“待澄清”中改）。新组件 `src/features/chat/MarkdownContent.tsx` 只用于助手正文，替换 `ChatWorkspace.tsx:361` 的调用。
  - 用 `components` 映射，把各元素逐一映射到 [tokens.md](../design/tokens.md) 的语义类：段落、h1–h6、有序/无序列表、GFM 任务列表、GFM 表格、引用、分隔线、行内代码、代码块、链接、删除线、图片。
  - 代码块组件 `CodeBlock`：围栏语言名用 `text-meta text-fg-secondary` 显示在左上角，右上角放复制图标按钮（`lucide-react` 的 `Copy`，`aria-label="复制代码"`；复制成功后约 1.5 秒内显示 `Check`，`aria-label` 改为“已复制”）；内容横向滚动，不自动换行。
  - 外链：新增 `src/services/opener.ts`，桌面端调用 `@tauri-apps/plugin-opener` 的 `openUrl`，浏览器预览模式调用 `window.open(url, "_blank", "noopener,noreferrer")`。`src-tauri` 引入 `tauri-plugin-opener` 并注册插件。capability 只新增一条带 scope 的 `opener:allow-open-url`，允许 `https://*` 与 `http://*`，同步更新 `config_contract.rs` 的期望集合。`opener.ts` 捕获 `openUrl` / `window.open` 的失败（scope 不匹配、插件报错），用现有提示组件显示“无法打开链接”，不产生未处理的 Promise rejection。
  - `config_contract.rs` 的 capability 解析改为穷举两种形状：字符串条目，以及 `{ identifier, allow?, deny? }` 对象条目；遇到其他形状或对象里出现其他键直接失败。对象条目的 `identifier` 一并纳入最小授权集合与现有的宽权限、通配检查。现状 `filter_map(Value::as_str)`（`config_contract.rs:187`）会静默跳过对象条目，本任务的 opener 条目正是第一个对象条目。
  - 纵深防御：`build_main_window` 增加 `on_navigation` 与 `on_new_window`（tauri 2.13 均已提供）：
    - `on_navigation` 只放行应用自身来源，判断逻辑写成纯函数 `is_app_navigation(url: &Url) -> bool`，按 (scheme, host, port) 三元组精确比较，不做前缀匹配。放行集合：`tauri://localhost`（macOS/Linux 生产态）、`http://tauri.localhost` 与 `https://tauri.localhost`（Windows 生产态，后者对应 `useHttpsScheme`），以及仅在 `cfg(debug_assertions)` 下放行的 `devUrl` `http://127.0.0.1:1420`；
    - `on_new_window` 一律返回 `NewWindowResponse::Deny`，防止中键、`target=_blank` 等新窗口请求绕过链接组件；
    - 链接组件同时处理 `onClick` 与 `onAuxClick`（中键），都 `preventDefault` 后走 `opener.ts`。
- 不做：
  - 语法高亮（见“待澄清” Q2）；数学公式（KaTeX）；Mermaid 图。
  - 原始 HTML 渲染：不接 `rehype-raw`，HTML 节点不生成 DOM。
  - 远程图片加载：Markdown 图片不发网络请求，渲染成链接文字（见行为规格）。
  - 消息级“复制整条回复”“重试”操作（patterns.md 第 3 节辅助操作另立任务）。
  - 用户消息的 Markdown 渲染（见“待澄清” Q1，默认不做）。
  - `opener:default` 宽权限、`reveal-item-in-dir`、打开本地文件路径。

## 行为规格
### 渲染
- 给定助手正文含 `# 标题`、`- 项`、`1. 项`、`> 引用`、`` `code` ``、`~~删~~`、`---`，那么分别渲染为对应语义元素（`h1`、`ul>li`、`ol>li`、`blockquote`、`code`、`del`、`hr`），类名只来自 tokens.md 的语义类。
- 给定 GFM 表格（含对齐行），那么渲染为 `table`，外层包一层横向可滚动容器；单元格用 `border-hairline` 分隔，不包卡片外框，也不加阴影。
- 给定 GFM 任务列表 `- [ ] a` / `- [x] b`，那么每项前显示只读状态图标（`Square` / `SquareCheck`，`aria-checked` 与文字一致），不可点击，也不渲染原生 `input[type=checkbox]`。
- 给定围栏代码块 ```` ```rust ````，那么渲染为 `pre>code`，左上角显示 `rust`。点击复制按钮后，剪贴板内容与代码原文逐字相同（不含语言名和末尾多余的换行），按钮图标切换为 `Check`，约 1.5 秒后恢复。
- 给定正文含 `<script>alert(1)</script>`、`<img src=x onerror=…>`、`<iframe>` 等原始 HTML，那么渲染结果中不存在 `script`、`img`、`iframe` 元素，也不存在任何 `on*` 属性。
- 给定 `![alt](https://example.com/a.png)`，那么不渲染 `img` 元素，而是渲染为文字为 `[图片] alt` 的外链（规则同链接）。
- 给定用户消息含 Markdown 语法，那么仍按现有 `renderParagraphs` 原样显示文本（Q1 默认值）。

### 流式稳定性
- 给定流式文本停在未闭合的代码围栏（```` ```ts\nconst a ````），那么渲染为代码块，内容是到当前位置为止的文本，不抛异常；围栏闭合后，围栏之后的文本恢复正文渲染。
- 给定表格只到达表头行、对齐行还没到，那么先按段落渲染；对齐行到达后切换为表格，不抛异常。
- 给定同一条消息依次追加 200 个增量，那么每次重渲染都不抛异常，最终 DOM 与一次性渲染全文的 DOM 相同。

### 链接
- 给定 `[文档](https://example.com/x)`，当点击时，那么调用 `preventDefault`，并且只调用一次 `openUrl("https://example.com/x")`，WebView 的 `location` 不变。
- 给定 `http://`、`https://` 之外的链接（`javascript:`、`file:`、`data:`、相对路径、`#锚点`、`tauri:`、`mailto:`），那么渲染为普通文本，不生成 `a` 元素（`mailto:` 是否放行见 Q3）。
- 给定浏览器预览模式（`!isTauriDesktop()`），当点击 https 链接时，那么调用 `window.open(url, "_blank", "noopener,noreferrer")`，不调用 Tauri 插件。
- 给定中键点击链接（`auxclick`，`button === 1`），那么同样 `preventDefault` 并只调用一次 `openUrl`。
- 给定 `openUrl` reject，那么显示“无法打开链接”提示，不抛出未处理的 rejection。
- 给定 `is_app_navigation` 收到 `tauri://localhost/`、`http://tauri.localhost/`、`https://tauri.localhost/x`，那么返回 `true`；debug 构建下收到 `http://127.0.0.1:1420/`，那么返回 `true`。
- 给定 `is_app_navigation` 收到外部 `https://example.com/`、`http://tauri.localhost.evil.com/`、`http://127.0.0.1:1420@evil.com/`、`http://127.0.0.1:1421/`、`http://localhost:1420/`，那么返回 `false`。

## 验收项
| id | 描述 | 检查命令 |
|---|---|---|
| A1 | `MarkdownContent.test.tsx` 覆盖上述渲染、原始 HTML 不生成元素、图片降级、任务列表只读图标、代码块复制（`navigator.clipboard.writeText` 被调用一次且参数为原文）、流式未闭合围栏/表格两种中间态、200 次增量与一次性渲染的 DOM 相等 | `bun run test -- src/features/chat/MarkdownContent.test.tsx` |
| A2 | 链接：`opener.test.ts` 覆盖桌面端走 `openUrl`、预览模式走 `window.open`、`openUrl` reject 时显示提示且无未处理 rejection；`MarkdownContent.test.tsx` 覆盖点击与中键点击都 `preventDefault`、非 http(s) 协议不生成 `a`；`ChatWorkspace.test.tsx` 断言用户消息不解析 Markdown（`# x` 原样显示、无 `h1`） | `bun run test` |
| A3 | Rust：`config_contract.rs` 穷举解析字符串与对象两种 capability 条目（未知形状或多余键直接失败），对象条目纳入宽权限与通配检查；精确断言 opener 条目的 `allow` 等于 `[{"url":"https://*"},{"url":"http://*"}]` 且无 `deny`；断言不出现 `opener:default`；新增反例测试：对象形式的 `{"identifier":"opener:default"}` 会被判失败。`is_app_navigation` 单测覆盖行为规格中全部放行与拒绝样例（含 `tauri.localhost.evil.com` 与 `127.0.0.1:1420@evil.com`） | `cargo test -p zach-agent` |
| A4 | 依赖与分层：`@tauri-apps/plugin-opener` 只在 `src/services/` 中被 import（现有 boundaries 规则会拦截违规）；`package.json` 新增的运行时依赖只有 `react-markdown`、`remark-gfm`、`@tauri-apps/plugin-opener`（审查时核对 diff） | `bun run lint && bun run typecheck` |
| A5 | E2E：`e2e/markdown-message.spec.ts` 用 `tauri-mock` 下发含标题、表格、任务列表、代码块、链接的助手消息，断言各元素存在、点击复制后按钮名变为“已复制”、点击链接后页面 URL 不变且 mock 记录到 `plugin:opener|open_url` 调用 | `bun run test:e2e` |
| A6 | 全量门禁 | `cargo fmt --all -- --check && cargo clippy --workspace --all-targets -- -D warnings && cargo test --workspace && bun run lint && bun run typecheck && bun run build && python harness/bin/hx.py check slop && python harness/bin/hx.py check tests && python harness/bin/hx.py check docs` |
| A7 | 内置浏览器亮/暗双模式截图（`t031-markdown-{light,dark}.png`，同屏含表格、代码块、引用、任务列表、链接），逐条核对 [anti-patterns.md](../design/anti-patterns.md) 第 2 节（重点：代码块不是“卡片套卡片”，引用不是彩色左竖条）；样式只用 [tokens.md](../design/tokens.md) 语义类，`design-guard` 零未豁免报错 | A5 的 Playwright 用例输出截图并人工核对 |

## 设计要点
- 选型：推荐 `react-markdown` + `remark-gfm`。它输出 React 元素，不经过 `dangerouslySetInnerHTML`；默认不渲染原始 HTML；`components` 映射能把每个元素对到 Token 类，`design-guard` 会照常扫描这些字符串。默认的 `urlTransform` 已经过滤 `javascript:` 等协议，本任务在 `a` 组件内再按 http(s) 白名单收紧一次。放弃 `markdown-it`：它输出 HTML 字符串，必须配 `dangerouslySetInnerHTML` 与 DOMPurify 一类的清洗器，XSS 面更大。
- 元素到 Token 的映射：
  - 段落 `text-body`，段落间距沿用 `space-y-3`；
  - h1–h3 用 `text-heading`，h4–h6 用 `text-body font-medium`。对话里不用 `text-title`，它只用于顶层视图；
  - 行内代码用 `rounded-xs bg-surface-subtle px-1 font-mono text-code`；
  - 代码块按 patterns.md 第 3 节；
  - 引用用 `border-l border-hairline pl-3 text-fg-secondary`。这是中性发丝线，不属于 anti-patterns 里的“异色左竖条”；
  - 链接用 `text-accent`，悬停加下划线，有 `focus-visible:ring-2 ring-accent`；
  - 表头用 `font-medium text-fg`。
- 流式性能：每个 `text_delta` 都会整段重新解析。先不做分块缓存，在 M1 冒烟中观察长回复（约 20 KB）的输入延迟；如果出现卡顿，另立任务按“已闭合的顶层块”做 memo。
- 涉及 IPC 权限，实现 PR 须调用 `reviewer` 审查。
- 真实 opener scope 的 glob 匹配只能在桌面端验证（E2E 走 `tauri-mock`）：M1 双平台冒烟清单加一项“点击助手消息中的 https 链接，在系统浏览器中打开，应用页面不跳转”。
- 涉及文件：`package.json`、`bun.lock`、`src/features/chat/{MarkdownContent.tsx,MarkdownContent.test.tsx,ChatWorkspace.tsx,ChatWorkspace.test.tsx}`、`src/services/{opener.ts,opener.test.ts}`、`src-tauri/{Cargo.toml,src/lib.rs,capabilities/default.json,tests/config_contract.rs}`、`e2e/{markdown-message.spec.ts,tauri-mock.ts}`。预计 diff 约 380 行。
- 风险标 high（任务表依赖与理由）：新增 opener 插件与 capability 权限，按规划规则属于“IPC 权限”。如果 Q3 决定不打开外链，链接只显示为文本，本任务可降为 medium。

## 待澄清
2026-12-04 人类确认：以下各项全部采纳推荐默认值，已写进行为规格。
- Q1 用户消息是否也渲染 Markdown？推荐**不渲染**：用户经常粘贴日志、路径和带 `*`、`#`、`_` 的代码片段，按 Markdown 解析会改变原意；原样显示也和输入框里看到的一致。
- Q2 代码块语法高亮：(a) 不做；(b) 轻量方案（`highlight.js` core 加按需注册约 10 种语言，约 30 KB gzip）；(c) `shiki`（WASM 引擎加语法包，体积 MB 级，首次高亮异步）。推荐 **(a) M1 不做**：高亮需要新增一组语法色 Token，还要补亮/暗对比度测试（tokens.md 2.1 节矩阵），超出本任务范围；等宽字体加纸面排版已经满足 patterns.md 第 3 节。如需高亮，另立任务并先扩 Token。
- Q3 外链协议白名单：推荐只允许 `https`、`http`，`mailto:` 显示为文本。如需 `mailto:`，capability scope 增加 `mailto:*`。
