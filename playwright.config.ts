import { defineConfig, devices } from "@playwright/test";

// 独立端口避免与本机同时运行的 `bun run tauri dev`（1420）冲突，也避免误复用旧服务。
const rawPort = process.env.E2E_PORT ?? "1421";
const e2ePort = Number(rawPort);
if (!Number.isInteger(e2ePort) || e2ePort <= 0 || e2ePort > 65535) {
  throw new Error(`无效的 E2E_PORT：${rawPort}，应为 1-65535 的整数`);
}
const baseURL = `http://127.0.0.1:${e2ePort}`;

export default defineConfig({
  testDir: "./e2e",
  // 只发现 *.spec.ts 端到端用例，避免误加载同目录给 Vitest 跑的 *.test.ts 单测/守卫。
  testMatch: /.*\.spec\.ts/,
  outputDir: "test-results",
  fullyParallel: true,
  forbidOnly: Boolean(process.env.CI),
  retries: process.env.CI ? 1 : 0,
  reporter: [["list"], ["html", { open: "never" }]],
  use: {
    baseURL,
    // 无论本地（retries: 0）还是 CI，首次失败都必须保存截图和 trace 到 test-results/。
    screenshot: "only-on-failure",
    trace: "retain-on-failure",
  },
  projects: [
    {
      name: "chromium",
      use: { ...devices["Desktop Chrome"] },
    },
  ],
  webServer: {
    // 监听 127.0.0.1（而非 localhost），避免 IPv6 ::1 绑定导致探测超时；
    // Vite 8 默认加项目级进程锁，--bypass-lock 允许与 1420 的开发态并存。
    command: `bunx vite --host 127.0.0.1 --port ${e2ePort} --strictPort --bypass-lock`,
    url: baseURL,
    reuseExistingServer: false,
    timeout: 60_000,
  },
});
