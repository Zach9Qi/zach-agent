import js from "@eslint/js";
import boundaries from "eslint-plugin-boundaries";
import reactHooks from "eslint-plugin-react-hooks";
import reactRefresh from "eslint-plugin-react-refresh";
import globals from "globals";
import tseslint from "typescript-eslint";

import archGuard from "./harness/eslint/arch-guard.js";
import designGuard from "./harness/eslint/design-guard.js";
import testGuard from "./harness/eslint/test-guard.js";

// 前端分层的全部元素类型，策略里“任意元素”要显式列出（boundaries 不接受空选择器）。
const ALL_ELEMENTS = ["types", "lib", "shared", "services", "features", "app", "dev-only", "test-support"];
const ENTRY = { file: { categories: "entry" } };
const APP_SHELL = { file: { categories: "app-shell" } };
const SERVICES_SHELL = { file: { categories: "services-shell" } };
const TYPES_IPC = { file: { categories: "types-ipc" } };
const TYPES_UI = { file: { categories: "types-ui" } };
const SCRIPT_EXTS = "{ts,tsx,mts,cts,js,jsx,mjs,cjs}";
// src 下所有脚本扩展名都要过分层检查，只列 ts/tsx 时 .mts/.js 等文件能整个绕过（T-002 首轮审查）。
const SRC_SCRIPTS = `src/**/*.${SCRIPT_EXTS}`;
const FORBIDDEN_EVENT_MODULE_SYNTAX = [
  {
    selector: 'ImportExpression[source.value="@tauri-apps/api/event"]',
    message:
      "禁止动态导入 @tauri-apps/api/event（ACL 仅放行 main 窗口 listen/unlisten 供受控拖放使用），业务事件推送请改用 tauri::ipc::Channel",
  },
  {
    selector:
      'CallExpression[callee.name="require"][arguments.0.value="@tauri-apps/api/event"]',
    message:
      "禁止引入 @tauri-apps/api/event（ACL 仅放行 main 窗口 listen/unlisten 供受控拖放使用），业务事件推送请改用 tauri::ipc::Channel",
  },
];
const FORBIDDEN_DRAG_DROP_SYNTAX = [
  {
    selector: 'CallExpression[callee.name="onDragDropEvent"]',
    message:
      "仅允许在 src/services/** 调用 getCurrentWebview().onDragDropEvent，请改用 @/services/chat 的 watchImageDrops",
  },
  {
    selector: 'CallExpression[callee.property.name="onDragDropEvent"]',
    message:
      "仅允许在 src/services/** 调用 getCurrentWebview().onDragDropEvent，请改用 @/services/chat 的 watchImageDrops",
  },
  {
    selector: 'ImportSpecifier[imported.name="onDragDropEvent"]',
    message:
      "仅允许在 src/services/** 导入或调用 onDragDropEvent，请改用 @/services/chat 的 watchImageDrops",
  },
];
const TYPES_IPC_FORBIDDEN_UI_SOURCE =
  "/^(?:react(?:\\/|-|$)|lucide-react(?:\\/|$)|\\/?~icons\\/|virtual[:/]icons\\/)/";
const FORBIDDEN_TYPES_IPC_DYNAMIC_SYNTAX = [
  {
    selector: `ImportExpression[source.value=${TYPES_IPC_FORBIDDEN_UI_SOURCE}]`,
    message: "types-ipc（src/types/ipc-*.ts）只能放纯后端 IPC DTO，不能动态导入 UI 框架包或图标模块",
  },
  {
    selector: `ImportExpression[source.type="TemplateLiteral"][source.expressions.length=0][source.quasis.0.value.cooked=${TYPES_IPC_FORBIDDEN_UI_SOURCE}]`,
    message: "types-ipc（src/types/ipc-*.ts）只能放纯后端 IPC DTO，不能动态导入 UI 框架包或图标模块",
  },
  {
    selector: `CallExpression[callee.name="require"][arguments.0.value=${TYPES_IPC_FORBIDDEN_UI_SOURCE}]`,
    message: "types-ipc（src/types/ipc-*.ts）只能放纯后端 IPC DTO，不能引入 UI 框架包或图标模块",
  },
];

export default tseslint.config(
  { ignores: ["dist", "coverage", "target", "src-tauri", "node_modules", "playwright-report", "test-results", ".claude"] },
  // JS 文件（含本配置文件）同样受基础规则约束，避免只校验 ts/tsx 留下盲区。
  {
    files: ["**/*.{js,jsx,mjs,cjs}"],
    extends: [js.configs.recommended],
    languageOptions: { parserOptions: { ecmaFeatures: { jsx: true } } },
    rules: { "no-console": "error" },
  },
  {
    files: ["**/*.{ts,tsx,mts,cts}"],
    extends: [js.configs.recommended, ...tseslint.configs.strict],
    languageOptions: {
      ecmaVersion: 2023,
      globals: globals.browser,
      parserOptions: { tsconfigRootDir: import.meta.dirname },
    },
    plugins: {
      "react-hooks": reactHooks,
      "react-refresh": reactRefresh,
    },
    rules: {
      ...reactHooks.configs.recommended.rules,
      "react-refresh/only-export-components": ["error", { allowConstantExport: true }],
      "@typescript-eslint/no-explicit-any": "error",
      "@typescript-eslint/ban-ts-comment": [
        "error",
        { "ts-expect-error": "allow-with-description", "ts-ignore": true, "ts-nocheck": true },
      ],
      "@typescript-eslint/consistent-type-imports": "error",
      "no-console": "error",
    },
  },
  {
    // harness/eslint/ 下的本地规则由 ESLint 在 Node 中加载。
    files: ["*.config.{js,mjs,cjs,ts}", "harness/**/*.{js,mjs}"],
    languageOptions: { globals: globals.node },
  },
  {
    // .pi/extensions/ 下的 pi CLI 扩展与 scripts/ 下的构建维护脚本跑在 Node/Bun 环境，不是 React 组件模块。
    files: [".pi/**/*.{ts,mts,cts}", "scripts/**/*.{ts,mts,cts}"],
    languageOptions: { globals: globals.node },
    rules: { "react-refresh/only-export-components": "off" },
  },
  {
    files: ["e2e/**/*.{ts,mts,cts}", "e2e-tauri/**/*.{ts,mts,cts}"],
    languageOptions: { globals: { ...globals.browser, ...globals.node } },
    rules: { "react-refresh/only-export-components": "off" },
  },
  // 防 AI 味视觉门禁（ADR-0006 第二层）：拦截 docs/design/anti-patterns.md 第 1 节的禁止模式，
  // 合法例外用 `design-waiver: 原因` 注释豁免。规则由 src/test/design-guard.test.ts 用正反样例锁住。
  {
    files: ["src/**/*.{ts,tsx}"],
    plugins: { design: designGuard },
    rules: { "design/design-guard": "error" },
  },
  // 控件尺寸档位与宽度体系棘轮守卫（G-15 / H-069）：禁止 Button 省略 size 或覆写高度/字号、禁止受控输入原语外包魔法宽度。
  {
    files: ["src/**/*.{ts,tsx}"],
    ignores: ["src/test/**", "src/**/*.test.*", "src/**/*.spec.*"],
    plugins: { design: designGuard },
    rules: { "design/control-rhythm": "error" },
  },
  // 该测试以字符串保存全部违规样例，开着规则会拦住样例本身；规则行为由它对内存片段 lintText 校验，不依赖这里。
  {
    files: ["src/test/design-guard.test.ts"],
    rules: { "design/design-guard": "off" },
  },
  // 前端架构复杂度棘轮（G-06）、IME Enter 提交守卫（H-056）与基础 UI 全局 DOM 查询守卫（G-10），正反样例锁在 src/test/arch-guard.test.ts。
  {
    files: ["src/**/*.{ts,tsx}"],
    ignores: ["src/test/**", "src/**/*.test.*", "src/**/*.spec.*"],
    plugins: { arch: archGuard },
    rules: {
      "arch/component-complexity": "error",
      "arch/require-ime-guard-on-enter": "error",
    },
  },
  {
    files: ["src/lib/ui/**/*.{ts,tsx}"],
    ignores: ["src/lib/ui/**/*.test.*", "src/lib/ui/**/*.spec.*"],
    plugins: { arch: archGuard },
    rules: { "arch/no-global-dom-query": "error" },
  },
  // 测试反模式 AST 守卫（防 CSS 类选择器、非白名单 data-* 探针、?raw 源码正则扫描与 E2E 琐碎 CSS 断言）。
  {
    files: ["src/**/*.test.tsx"],
    plugins: { "test-guard": testGuard },
    rules: { "test-guard/no-brittle-selectors": "error" },
  },
  {
    files: ["src/test/**/*.{ts,tsx}"],
    plugins: { "test-guard": testGuard },
    rules: { "test-guard/no-raw-glob-source-scan": "error" },
  },
  {
    files: ["e2e/**/*.{ts,mts,cts}"],
    plugins: { "test-guard": testGuard },
    rules: { "test-guard/no-trivial-e2e-css": "error" },
  },
  // 前端分层（docs/architecture/overview.md、ADR-0003、ADR-0024 第 3 节、ADR-0029 第 2 节）：
  // types → lib（纯通用原语）→ shared / services → features（含 features/<domain>/state/）→ app，另设独立 dev-only（src/dev/）；
  // services 是唯一能调用 Tauri IPC 的层；features 之间互不依赖；app 仅允许调用窗口壳 services-shell（src/services/window.ts），禁止直调业务 services；
  // dev-only 仅允许 app（src/app/App.tsx）动态懒加载。报错信息直接写修复方法，规则由 src/test/layering.test.ts 用正反样例锁住。
  {
    files: [SRC_SCRIPTS],
    plugins: { boundaries },
    settings: {
      // 让 boundaries 能把 "@/..." 别名解析成真实文件，再判断目标属于哪一层。
      "import/resolver": { typescript: { project: "./tsconfig.json" } },
      "boundaries/include": ["src/**/*"],
      "boundaries/elements": [
        { type: "types", pattern: "src/types", partialMatch: false },
        { type: "lib", pattern: "src/lib", partialMatch: false },
        { type: "shared", pattern: "src/shared", partialMatch: false },
        { type: "services", pattern: "src/services", partialMatch: false },
        { type: "features", pattern: "src/features/*", partialMatch: false, capture: ["feature"] },
        { type: "app", pattern: "src/app", partialMatch: false },
        // 开发态视觉样板等非生产代码独立隔离，避免与生产 feature 混放。
        { type: "dev-only", pattern: "src/dev", partialMatch: false },
        // 测试基础设施不属于业务分层，单独归类，避免被 no-unknown-files 误报。
        { type: "test-support", pattern: "src/test", partialMatch: false },
      ],
      // 入口文件、应用壳入口、窗口壳服务与纯 IPC / UI 类型按文件描述符细分类别（G-03 / ADR-0029），覆盖全部脚本扩展名防止绕过。
      "boundaries/files": [
        { pattern: "src/main.tsx", category: "entry" },
        { pattern: "src/app/App.tsx", category: "app-shell" },
        { pattern: "src/services/window.ts", category: "services-shell" },
        { pattern: `src/types/**/ipc-*.${SCRIPT_EXTS}`, category: "types-ipc" },
        { pattern: `src/types/**/ui-*.${SCRIPT_EXTS}`, category: "types-ui" },
      ],
    },
    rules: {
      // 不归属任何层的文件（如新建 src/utils/）既不受分层约束也能直接调 Tauri，必须拦住。
      // 该规则不支持自定义信息；修复方法：按职责移到 types/lib/shared/services/features/app/dev 之一，
      // 确需新增顶层目录时先更新 docs/architecture/overview.md 与本配置。
      "boundaries/no-unknown-files": "error",
      "no-restricted-imports": [
        "error",
        {
          paths: [
            {
              name: "@tauri-apps/api/event",
              message:
                "禁止导入 @tauri-apps/api/event（ACL 仅放行 main 窗口 listen/unlisten 供受控拖放使用），业务事件推送请改用 tauri::ipc::Channel",
            },
          ],
        },
      ],
      "no-restricted-syntax": ["error", ...FORBIDDEN_EVENT_MODULE_SYNTAX, ...FORBIDDEN_DRAG_DROP_SYNTAX],
      "boundaries/dependencies": [
        "error",
        {
          default: "disallow",
          // 外部包与同元素内部依赖（如 src/types/ 下 ipc-* 与 ui-* 隔离）都过策略。
          checkAllOrigins: true,
          checkInternals: true,
          message:
            "{{ from.element.types.[0] }} 不能依赖 {{ to.element.types.[0] }}：前端分层只允许 types → lib → shared / services → features → app 单向依赖（dev-only 仅限 src/app/App.tsx 动态加载），把代码移到更低的层或通过参数注入",
          policies: [
            // 第三方包、Node 内置模块默认放行，Tauri 包在后面的策略里单独收紧（后匹配的策略生效）。
            {
              from: [{ element: { type: ALL_ELEMENTS } }, ENTRY],
              allow: { to: { module: { origin: ["external", "core"] } } },
            },
            { from: { element: { type: "types" } }, allow: { to: { element: { type: "types" } } } },
            {
              from: { element: { type: "types" } },
              disallow: { to: TYPES_UI },
              message:
                "纯 IPC 或基础类型文件（src/types/ipc-*.ts 等）不能依赖前端视图/导航类型（src/types/ui-*.ts）",
            },
            { from: TYPES_UI, allow: { to: TYPES_UI } },
            {
              from: TYPES_IPC,
              disallow: {
                to: {
                  module: {
                    origin: "external",
                    source: [
                      "react",
                      "react-*",
                      "lucide-react",
                      "~icons",
                      "~icons/**",
                      "/~icons/**",
                      "virtual:icons",
                      "virtual:icons/**",
                      "virtual/icons/**",
                    ],
                  },
                },
              },
              message: "types-ipc（src/types/ipc-*.ts）只能放纯后端 IPC DTO，不能依赖 UI 框架包",
            },
            {
              from: { element: { type: "types" } },
              disallow: { to: { element: { type: ["lib", "shared", "services", "features", "app", "dev-only"] } } },
              message:
                "types 是最底层，只能放类型声明，不能 import {{ to.element.types.[0] }}：把运行时逻辑移到 lib 或更高的层，types 里只保留 interface/type",
            },
            {
              from: { element: { type: "lib" } },
              allow: { to: { element: { type: ["lib"] } } },
            },
            {
              from: { element: { type: "lib" } },
              disallow: { to: { element: { type: ["types"] } } },
              message:
                "lib 只放纯通用工具与无头 UI 原语，不能依赖业务类型（src/types/*）：需要业务 IPC DTO 或视图类型的跨 feature 组件请移入 src/shared",
            },
            {
              from: { element: { type: "lib" } },
              disallow: { to: TYPES_IPC },
              message:
                "lib 只放纯通用工具与无头 UI 原语，不能依赖业务 IPC DTO（src/types/ipc-*.ts）：涉及业务契约的跨 feature 组件或元数据请移入 src/shared",
            },
            {
              from: { element: { type: "lib" } },
              disallow: { to: TYPES_UI },
              message:
                "lib 只放纯通用工具与无头 UI 原语，不能依赖前端业务视图类型（src/types/ui-*.ts）：将前端业务视图类型留在 shared/features/app",
            },
            {
              from: { element: { type: "lib" } },
              disallow: { to: { element: { type: ["shared", "services", "features", "app", "dev-only"] } } },
              message:
                "lib 只放纯通用工具与无头 UI 原语，不能 import {{ to.element.types.[0] }}：需要 IPC、业务共享或业务状态时请移入 src/shared 或由调用方通过参数注入",
            },
            {
              from: { element: { type: "shared" } },
              allow: { to: { element: { type: ["types", "lib", "shared"] } } },
            },
            {
              from: { element: { type: "shared" } },
              disallow: { to: { element: { type: ["services", "features", "app", "dev-only"] } } },
              message:
                "shared 只能依赖 types/lib/shared，不能 import {{ to.element.types.[0] }}：shared 只放跨 feature 业务共享组件与纯元数据，不直接依赖 IPC 服务或具体页面",
            },
            {
              from: { element: { type: "services" } },
              allow: { to: { element: { type: ["types", "lib", "services"] } } },
            },
            {
              from: { element: { type: "services" } },
              disallow: { to: TYPES_UI },
              message:
                "services 只能依赖纯 IPC 类型（src/types/ipc-*.ts），不能 import types-ui（src/types/ui-*.ts）：将后端契约放进 ipc-*.ts，前端运行态与导航枚举留在 features/app",
            },
            {
              from: { element: { type: "services" } },
              disallow: { to: { element: { type: ["shared", "features", "app", "dev-only"] } } },
              message:
                "services 不能依赖 shared、features、app 或 dev-only：service 只封装 IPC 与数据访问，UI 组件与业务共享视图留在 shared/features 里",
            },
            {
              from: { element: { type: "features" } },
              allow: { to: { element: { type: ["types", "lib", "shared", "services"] } } },
            },
            {
              from: { element: { type: "features" } },
              disallow: { to: { element: { type: "features" } } },
              message:
                "features 之间不能互相依赖，把共享逻辑移到 shared、services 或 lib（{{ from.element.captured.feature }} 正在 import {{ to.element.captured.feature }}）",
            },
            {
              from: { element: { type: "features" } },
              allow: {
                to: {
                  element: {
                    type: "features",
                    captured: { feature: "{{ from.element.captured.feature }}" },
                  },
                },
              },
            },
            {
              from: { element: { type: "features" } },
              disallow: { to: { element: { type: ["app", "dev-only"] } } },
              message:
                "features 不能依赖 {{ to.element.types.[0] }}：组装逻辑留在 app，开发态样板页仅允许 app 动态加载",
            },
            {
              from: { element: { type: "app" } },
              allow: {
                to: {
                  element: { type: ["types", "lib", "shared", "features", "app"] },
                },
              },
            },
            {
              from: { element: { type: "app" } },
              disallow: { to: { element: { type: "services" } } },
              message:
                "app 层只负责工作台薄壳组合，不能直接依赖业务 services：请将领域状态机与 IPC 调用迁入 src/features/<domain>/state/（仅窗口壳 src/services/window.ts 放行）",
            },
            {
              from: { element: { type: "app" } },
              allow: { to: SERVICES_SHELL },
            },
            {
              from: { element: { type: "app" } },
              disallow: { to: { element: { type: "dev-only" } } },
              message:
                "非 App.tsx 的 src/app/* 不能依赖 dev-only（src/dev/）：开发态模块仅允许 src/app/App.tsx 经 import.meta.env.DEV ? lazy(...) : null 动态加载",
            },
            {
              from: APP_SHELL,
              allow: { to: { element: { type: "dev-only" } } },
            },
            {
              from: { element: { type: "dev-only" } },
              allow: { to: { element: { type: ["types", "lib", "shared", "dev-only"] } } },
            },
            {
              from: { element: { type: "dev-only" } },
              disallow: { to: { element: { type: ["services", "features", "app"] } } },
              message:
                "dev-only（src/dev/）只能依赖 types/lib/shared 及其自身，不能 import {{ to.element.types.[0] }}：开发样板页应与生产业务页面及 IPC 服务解耦",
            },
            {
              from: [{ element: { type: ["types", "lib", "shared", "services", "features"] } }, ENTRY],
              disallow: { to: { element: { type: "dev-only" } } },
              message:
                "不能依赖 dev-only（src/dev/）：开发态模块仅允许 src/app/App.tsx 经 import.meta.env.DEV ? lazy(...) : null 动态加载",
            },
            { from: ENTRY, allow: { to: { element: { type: "app" } } } },
            {
              from: ENTRY,
              disallow: {
                to: { element: { type: ["types", "lib", "shared", "services", "features", "dev-only", "test-support"] } },
              },
              message:
                "src/main.tsx 只负责挂载 src/app，不能 import {{ to.element.types.[0] }}：把组装逻辑移到 src/app，main.tsx 只 import @/app/*",
            },
            {
              from: { element: { type: ALL_ELEMENTS } },
              disallow: { to: ENTRY },
              message:
                "{{ from.element.types.[0] }} 不能依赖入口文件 src/main.tsx：共享装配逻辑请留在 src/app 或更低分层",
            },
            {
              from: { element: { type: "test-support" } },
              allow: { to: { element: { type: ALL_ELEMENTS } } },
            },
            {
              from: [{ element: { type: ["types", "lib", "shared", "features", "app", "dev-only"] } }, ENTRY],
              disallow: { to: { module: { origin: "external", source: "@tauri-apps/*" } } },
              message:
                "只有 services 能调用 Tauri IPC（@tauri-apps/*）：在 src/services 里封装一个函数，再在当前文件里调用这个函数",
            },
          ],
        },
      ],
    },
  },
  {
    files: [`src/services/**/*.${SCRIPT_EXTS}`],
    rules: {
      "no-restricted-syntax": ["error", ...FORBIDDEN_EVENT_MODULE_SYNTAX],
    },
  },
  {
    // virtual/未落盘的 ~icons/* 模块不经过磁盘解析，用 AST 级 no-restricted-imports（regex）与 no-restricted-syntax
    // 兜底禁止 types-ipc 静态/动态引入 UI 框架与全部 4 种 Iconify 虚拟前缀。
    files: [`src/types/**/ipc-*.${SCRIPT_EXTS}`],
    rules: {
      "no-restricted-imports": [
        "error",
        {
          paths: [
            {
              name: "@tauri-apps/api/event",
              message:
                "禁止导入 @tauri-apps/api/event（ACL 仅放行 main 窗口 listen/unlisten 供受控拖放使用），业务事件推送请改用 tauri::ipc::Channel",
            },
            {
              name: "react",
              message: "types-ipc（src/types/ipc-*.ts）只能放纯后端 IPC DTO，不能依赖 UI 框架包",
            },
            {
              name: "lucide-react",
              message: "types-ipc（src/types/ipc-*.ts）只能放纯后端 IPC DTO，不能依赖 UI 框架包",
            },
          ],
          patterns: [
            {
              regex: "^(?:react-|lucide-react/|/?~icons/|virtual[:/]icons/)",
              message: "types-ipc（src/types/ipc-*.ts）只能放纯后端 IPC DTO，不能依赖 UI 框架包或图标模块",
            },
          ],
        },
      ],
      "no-restricted-syntax": [
        "error",
        ...FORBIDDEN_EVENT_MODULE_SYNTAX,
        ...FORBIDDEN_DRAG_DROP_SYNTAX,
        ...FORBIDDEN_TYPES_IPC_DYNAMIC_SYNTAX,
      ],
    },
  },
);
