import os from "node:os";
import { fileURLToPath } from "node:url";

import { transform as transformSvgr } from "@svgr/core";
import tailwindcss from "@tailwindcss/vite";
import react from "@vitejs/plugin-react";
import { ExternalPackageIconLoader } from "unplugin-icons/loaders";
import Icons from "unplugin-icons/vite";
import { defineConfig } from "vitest/config";

// Tauri CLI 通过 TAURI_DEV_HOST 告知移动端调试地址。桌面开发时固定监听 127.0.0.1：
// 监听 localhost 时 Vite 可能只绑定 IPv6 的 ::1，tauri dev 按 IPv4 探测会一直等待。
const devHost = process.env.TAURI_DEV_HOST ?? "127.0.0.1";

const LUCIDE_ROOT_ATTR_RE =
  /\s(?:fill="none"|stroke="currentColor"|stroke-linecap="round"|stroke-linejoin="round"|stroke-width="2")(?=\s|\/?>)/g;
const NON_DOM_KEBAB_ATTR_RE = /\b(?!aria-|data-)([a-z]+)-([a-z][a-z0-9-]*)=/g;

function toCamelCaseAttr(_match: string, head: string, tail: string): string {
  return `${head}${tail.replace(/(^|-)([a-z0-9])/g, (_all, _dash, ch: string) => ch.toUpperCase())}=`;
}

// 把含 <defs> 内部 id（如 linearGradient）的图标改写为按实例 React.useId() 作用域化，
// 防止同页挂载多份同品牌图标且首个位于 hidden 容器时 url(#id) 或 href="#id" 解析到隐藏节点导致图标变空白。
async function compileBrandIcon(svg: string): Promise<string> {
  const jsx = await transformSvgr(svg, {
    plugins: ["@svgr/plugin-jsx"],
    ref: true,
    titleProp: true,
  });
  const ids = [...new Set([...jsx.matchAll(/\bid="([^"]+)"/g)].map((m) => m[1] ?? ""))].filter(
    (id) =>
      id !== "" &&
      (jsx.includes(`url(#${id})`) ||
        jsx.includes(`href="#${id}"`) ||
        jsx.includes(`xlinkHref="#${id}"`)),
  );
  if (ids.length === 0) return jsx;

  let scoped = jsx
    .replace("}, ref) => <svg", "}, ref) => {\n  const __uid = React.useId();\n  return <svg")
    .replace("</svg>;", "</svg>;\n};");
  for (const id of ids) {
    const escaped = id.replace(/[.*+?^${}()|[\]\\]/g, "\\$&");
    scoped = scoped
      .replace(new RegExp(`\\bid="${escaped}"`, "g"), `id={\`\${__uid}-${id}\`}`)
      .replace(new RegExp(`"url\\(#${escaped}\\)"`, "g"), `{\`url(#\${__uid}-${id})\`}`)
      .replace(
        new RegExp(`\\b(xlinkHref|href)="#${escaped}"`, "g"),
        `$1={\`#\${__uid}-${id}\`}`,
      );
  }
  return scoped;
}

// @iconify-json/lucide 将默认描边/填充属性写在子元素（<g>/<path>）上且不含 <defs> 渐变：
// 构建期将其提升到根 <svg> 并支持 `size` / `strokeWidth` props 与 `className="fill-current"` 继承，
// 同时绕开 SVGR/Babel 转换以压降冷编译与 Vitest 启动开销；若含 <defs> 或非常规语法则回退 SVGR。
async function compileLucideIcon(svg: string, icon: string): Promise<string> {
  const bodyMatch = /^<svg\b([^>]*)>([\s\S]*)<\/svg>\s*$/.exec(svg.trim());
  if (!bodyMatch) return compileBrandIcon(svg);
  const [, rootAttrs = "", rawBody = ""] = bodyMatch;
  if (
    rawBody.includes("<defs") ||
    rawBody.includes("url(#") ||
    rawBody.includes('href="#') ||
    rawBody.includes("{") ||
    rawBody.includes("}") ||
    /\bclass=/.test(rawBody)
  ) {
    return compileBrandIcon(svg);
  }
  const hasStroke = rawBody.includes('stroke="currentColor"');
  const viewBox = /\bviewBox="([^"]+)"/.exec(rootAttrs)?.[1] ?? "0 0 24 24";
  let body = rawBody.replace(LUCIDE_ROOT_ATTR_RE, "").trim();
  // 仅当整段 body 被单一无属性 <g>...</g> 包裹且内部无其他 <g> 时才剥除，避免破坏兄弟/嵌套分组。
  if (body.startsWith("<g>") && body.endsWith("</g>")) {
    const inner = body.slice(3, -4);
    if (!inner.includes("<g") && !inner.includes("</g>")) {
      body = inner;
    }
  }
  const jsxBody = body.replace(NON_DOM_KEBAB_ATTR_RE, toCamelCaseAttr);
  const displayName = JSON.stringify(`Lucide(${icon})`);
  const strokeLines = hasStroke
    ? [
        '      stroke="currentColor"',
        "      strokeWidth={strokeWidth}",
        '      strokeLinecap="round"',
        '      strokeLinejoin="round"',
      ]
    : [];
  const params = hasStroke
    ? "{ size = 24, width, height, strokeWidth = 2, title, ...props }"
    : "{ size = 24, width, height, title, ...props }";
  return [
    'import * as React from "react";',
    `const LucideIcon = React.forwardRef(function LucideIcon(${params}, ref) {`,
    "  return (",
    "    <svg",
    "      ref={ref}",
    '      xmlns="http://www.w3.org/2000/svg"',
    "      width={width ?? size}",
    "      height={height ?? size}",
    `      viewBox=${JSON.stringify(viewBox)}`,
    '      fill="none"',
    ...strokeLines,
    "      {...props}",
    "    >",
    "      {title ? <title>{title}</title> : null}",
    `      ${jsxBody}`,
    "    </svg>",
    "  );",
    "});",
    `LucideIcon.displayName = ${displayName};`,
    "export default LucideIcon;",
    "",
  ].join("\n");
}

async function compileReactIcon(svg: string, collection: string, icon: string): Promise<string> {
  if (collection === "lucide") {
    return compileLucideIcon(svg, icon);
  }
  return compileBrandIcon(svg);
}

export default defineConfig({
  // 全站图标统一在构建期由 unplugin-icons 从本地 Iconify JSON 集按需内联，运行时不联网：
  // 常规交互图标走 @iconify-json/lucide（~icons/lucide/*），厂商与终端 shell 官方 logo
  // 走 @proj-airi/lobe-icons 与 @iconify-json/{devicon,vscode-icons,logos}。
  plugins: [
    react(),
    // Vitest 仅通过 ?raw 读取 Token 样式源码，跳过 @tailwindcss/vite 避免测试启动时触发全仓 CSS 扫描编译。
    ...(process.env.VITEST ? [] : [tailwindcss()]),
    Icons({
      compiler: { compiler: compileReactIcon, extension: "jsx" },
      scale: 1,
      customCollections: {
        ...ExternalPackageIconLoader("@proj-airi/lobe-icons"),
      },
    }),
  ],
  resolve: {
    alias: { "@": fileURLToPath(new URL("./src", import.meta.url)) },
  },
  // 端口固定，tauri.conf.json 的 devUrl 依赖它；被占用时直接失败，而不是悄悄换端口。
  clearScreen: false,
  server: {
    port: 1420,
    strictPort: true,
    host: devHost,
    watch: { ignored: ["**/src-tauri/**", "**/target/**"] },
  },
  envPrefix: ["VITE_", "TAURI_ENV_"],
  build: {
    target: "es2022",
    sourcemap: Boolean(process.env.TAURI_ENV_DEBUG),
  },
  test: {
    // 不注入全局 describe/expect，测试文件显式 import，避免源码误用全局变量也能通过类型检查。
    globals: false,
    restoreMocks: true,
    // vmThreads 按 worker 复用 jsdom 后内存/启动开销大幅下降；本地多核机最高用 14 worker，CI 少核机自动贴合核心数防争抢。
    maxWorkers: Math.min(14, Math.max(2, os.availableParallelism())),
    testTimeout: 15_000,
    // vitest 默认把 CSS 导入替换成空串，连 ?raw 也拿不到原文；只放行 Token 真相源与子样式模块（供
    // src/test/design-tokens.test.ts、design-guard.test.ts、frontend-hygiene.test.ts 解析）和
    // Tailwind 默认主题（供 src/test/design-guard.test.ts 读取色族名）。组件测试不导入它们，不受影响。
    css: { include: [/src[\\/]styles\.css/, /src[\\/]styles[\\/].*\.css/, /tailwindcss[\\/]theme\.css/] },
    // 常规 UI / 单测用 vmThreads（保持文件级 VM 隔离的同时按 worker 复用 jsdom，消除 50+ 次 jsdom 冷启动）；
    // 需要真实 Node 上下文的守卫测试按域拆分为 node-guards / harness-guards，
    // 避免日常前端单测拉起 Python hook.py 子进程。
    projects: [
      {
        extends: true,
        test: {
          name: "ui",
          pool: "vmThreads",
          environment: "jsdom",
          setupFiles: ["./src/test/setup.ts"],
          include: ["src/**/*.test.{ts,tsx}"],
          exclude: [
            "src/test/arch-guard.test.ts",
            "src/test/design-guard.test.ts",
            "src/test/frontend-hygiene.test.ts",
            "src/test/layering.test.ts",
            "src/test/test-guard.test.ts",
          ],
        },
      },
      {
        extends: true,
        test: {
          name: "node-guards",
          pool: "threads",
          environment: "node",
          include: [
            "src/test/arch-guard.test.ts",
            "src/test/design-guard.test.ts",
            "src/test/frontend-hygiene.test.ts",
            "src/test/layering.test.ts",
            "src/test/test-guard.test.ts",
            "scripts/**/*.test.ts",
          ],
        },
      },
      {
        extends: true,
        test: {
          name: "harness-guards",
          pool: "forks",
          environment: "node",
          include: [".pi/**/*.test.ts"],
        },
      },
    ],
  },
});
