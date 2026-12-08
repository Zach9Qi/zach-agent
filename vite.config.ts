import os from "node:os";
import { fileURLToPath } from "node:url";

import tailwindcss from "@tailwindcss/vite";
import react from "@vitejs/plugin-react";
import Icons from "unplugin-icons/vite";
import { defineConfig } from "vitest/config";

// Tauri CLI 通过 TAURI_DEV_HOST 告知移动端调试地址。桌面开发时固定监听 127.0.0.1：
// 监听 localhost 时 Vite 可能只绑定 IPv6 的 ::1，tauri dev 按 IPv4 探测会一直等待。
const devHost = process.env.TAURI_DEV_HOST ?? "127.0.0.1";

export default defineConfig({
  // 厂商彩色 logo 在构建期从本地 @iconify-json/* 按需内联成 React 组件（~icons/<集合>/<图标>），
  // 运行时不联网；常规交互图标仍走 lucide-react。
  plugins: [react(), tailwindcss(), Icons({ compiler: "jsx", jsx: "react", scale: 1 })],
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
    setupFiles: ["./src/test/setup.ts"],
    restoreMocks: true,
    // vmThreads 按 worker 复用 jsdom 后内存/启动开销大幅下降；本地多核机最高用 6 worker，CI 少核机自动贴合核心数防争抢。
    maxWorkers: Math.min(6, Math.max(2, os.availableParallelism())),
    testTimeout: 15_000,
    // vitest 默认把 CSS 导入替换成空串，连 ?raw 也拿不到原文；只放行 Token 真相源（供
    // src/test/design-tokens.test.ts 解析）和 Tailwind 默认主题（供 src/test/design-guard.test.ts 读取色族名）。
    // 组件测试不导入它们，不受影响。
    css: { include: [/src[\\/]styles\.css/, /tailwindcss[\\/]theme\.css/] },
    // 常规 UI / 单测用 vmThreads（保持文件级 VM 隔离的同时按 worker 复用 jsdom，消除 50+ 次 jsdom 冷启动）；
    // 需要真实 Node 上下文（ESLint lintFiles、E2E 清单/AST 守卫与 pi 真实子进程）的守卫测试单独走 forks + node。
    projects: [
      {
        extends: true,
        test: {
          name: "ui",
          pool: "vmThreads",
          environment: "jsdom",
          include: ["src/**/*.test.{ts,tsx}"],
          exclude: ["src/test/design-guard.test.ts", "src/test/layering.test.ts"],
        },
      },
      {
        extends: true,
        test: {
          name: "node-guards",
          pool: "forks",
          environment: "node",
          include: [
            "src/test/design-guard.test.ts",
            "src/test/layering.test.ts",
            ".pi/**/*.test.ts",
            "e2e/screenshot.test.ts",
          ],
        },
      },
    ],
  },
});
