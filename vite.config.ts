import os from "node:os";
import { fileURLToPath } from "node:url";

import tailwindcss from "@tailwindcss/vite";
import react from "@vitejs/plugin-react";
import { ExternalPackageIconLoader } from "unplugin-icons/loaders";
import Icons from "unplugin-icons/vite";
import { defineConfig } from "vitest/config";

import { compileReactIcon } from "./scripts/vite-icon-compiler.ts";

// Tauri CLI 通过 TAURI_DEV_HOST 告知移动端调试地址。桌面开发时固定监听 127.0.0.1：
// 监听 localhost 时 Vite 可能只绑定 IPv6 的 ::1，tauri dev 按 IPv4 探测会一直等待。
const devHost = process.env.TAURI_DEV_HOST ?? "127.0.0.1";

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
