import { type ChildProcess, execFileSync, spawn } from "node:child_process";
import fs from "node:fs";
import http from "node:http";
import net from "node:net";
import os from "node:os";
import path from "node:path";
import { fileURLToPath } from "node:url";

import { type Browser, remote } from "webdriverio";

const REPO_ROOT = path.resolve(path.dirname(fileURLToPath(import.meta.url)), "..");
const SCREENSHOT_DIR = path.join(REPO_ROOT, "test-results", "tauri-smoke");

export interface RuntimeErrorRecord {
  kind: "error" | "unhandledrejection" | "csp";
  message: string;
}

export interface StopAppResult {
  exitedGracefully: boolean;
}

export interface RunningTauriApp {
  browser: Browser;
  dataDir: string;
  port: number;
  readRuntimeErrors: () => Promise<RuntimeErrorRecord[]>;
  saveScreenshot: (label: string) => Promise<string>;
  stop: () => Promise<StopAppResult>;
}

export interface LaunchTauriAppOptions {
  /** 复用已有隔离根目录以验证重启后的 SQLite / 凭据持久化恢复。 */
  dataDir?: string;
}

export function resolveTauriSmokeBinary(): string {
  const override = process.env.ZACH_AGENT_TAURI_BIN?.trim();
  if (override) {
    return path.resolve(override);
  }
  const exe = process.platform === "win32" ? "zach-agent-e2e.exe" : "zach-agent-e2e";
  return path.join(REPO_ROOT, "target", "tauri-smoke", exe);
}

export function createIsolatedDataDir(prefix = "zach-agent-tauri-smoke-"): string {
  return fs.mkdtempSync(path.join(os.tmpdir(), prefix));
}

const TRANSIENT_FS_LOCK_CODES = new Set(["EBUSY", "EPERM", "ENOTEMPTY", "EACCES"]);

function isTransientFsLockError(error: unknown): boolean {
  if (typeof error !== "object" || error === null || !("code" in error)) {
    return false;
  }
  const code = (error as { code?: unknown }).code;
  return typeof code === "string" && TRANSIENT_FS_LOCK_CODES.has(code);
}

async function rmWithRetry(target: string, timeoutMs: number): Promise<void> {
  const deadline = Date.now() + timeoutMs;
  let lastError: unknown;
  while (true) {
    if (!fs.existsSync(target)) {
      return;
    }
    try {
      await fs.promises.rm(target, { recursive: true, force: true });
      return;
    } catch (error) {
      lastError = error;
      if (!isTransientFsLockError(error) || Date.now() >= deadline) {
        throw lastError;
      }
      await sleep(300);
    }
  }
}

export async function removeIsolatedDataDir(dir: string): Promise<void> {
  if (!fs.existsSync(dir)) return;

  // 先严格清理应用自有持久化目录与测试凭据，确认 SQLite / 配置句柄已随应用退程释放。
  for (const sub of ["config", "data", "credentials.json"]) {
    await rmWithRetry(path.join(dir, sub), 8_000);
  }

  // Windows CI 下 msedgewebview2.exe 后台子进程可能在主进程退出后延迟数秒释放 EBWebView 锁。
  try {
    await rmWithRetry(dir, 10_000);
  } catch (error) {
    if (process.platform === "win32" && isTransientFsLockError(error)) {
      const code = (error as { code?: string }).code ?? "LOCKED";
      process.stderr.write(
        `[tauri-smoke] 跳过临时目录 WebView2 残留锁清理（${code}）：${dir}\n`,
      );
      return;
    }
    throw error;
  }
}

function allocateLoopbackPort(): Promise<number> {
  return new Promise((resolve, reject) => {
    const srv = net.createServer();
    srv.once("error", reject);
    srv.listen(0, "127.0.0.1", () => {
      const addr = srv.address();
      if (!addr || typeof addr === "string") {
        srv.close(() => reject(new Error("无法分配空闲回环端口")));
        return;
      }
      const { port } = addr;
      srv.close((err) => {
        if (err) {
          reject(err);
          return;
        }
        resolve(port);
      });
    });
  });
}

function probeWebDriverReady(port: number): Promise<boolean> {
  return new Promise((resolve) => {
    const req = http.get(
      {
        host: "127.0.0.1",
        port,
        path: "/status",
        timeout: 1_500,
      },
      (res) => {
        const chunks: Buffer[] = [];
        res.on("data", (chunk: Buffer) => chunks.push(chunk));
        res.on("end", () => {
          if (res.statusCode !== 200) {
            resolve(false);
            return;
          }
          try {
            const parsed = JSON.parse(Buffer.concat(chunks).toString("utf-8")) as {
              value?: { ready?: boolean };
            };
            resolve(parsed.value?.ready === true);
          } catch {
            resolve(false);
          }
        });
      },
    );
    req.on("error", () => resolve(false));
    req.on("timeout", () => {
      req.destroy();
      resolve(false);
    });
  });
}

function sleep(ms: number): Promise<void> {
  return new Promise((resolve) => {
    setTimeout(resolve, ms);
  });
}

async function waitForWebDriverReady(
  port: number,
  child: ChildProcess,
  outputLog: string[],
  timeoutMs = 30_000,
): Promise<void> {
  const deadline = Date.now() + timeoutMs;
  while (Date.now() < deadline) {
    if (child.exitCode !== null) {
      throw new Error(
        `Tauri 进程在 WebDriver 就绪前退出（exitCode=${child.exitCode}）：\n${outputLog.join("")}`,
      );
    }
    if (await probeWebDriverReady(port)) {
      return;
    }
    await sleep(150);
  }
  throw new Error(
    `等待内置 WebDriver（127.0.0.1:${port}/status）就绪超时（${timeoutMs}ms）：\n${outputLog.join("")}`,
  );
}

async function terminateProcessTree(child: ChildProcess, graceMs = 6_000): Promise<boolean> {
  if (child.exitCode !== null || child.signalCode !== null || child.killed) {
    return true;
  }
  const exited = new Promise<void>((resolve) => {
    child.once("exit", () => resolve());
  });
  const exitedInTime = await Promise.race([
    exited.then(() => true),
    sleep(graceMs).then(() => false),
  ]);
  if (exitedInTime) {
    return true;
  }

  if (process.platform === "win32" && child.pid !== undefined) {
    try {
      execFileSync("taskkill", ["/PID", String(child.pid), "/T", "/F"], {
        stdio: "ignore",
      });
    } catch {
      child.kill();
    }
  } else if (child.pid !== undefined) {
    try {
      process.kill(-child.pid, "SIGKILL");
    } catch {
      child.kill("SIGKILL");
    }
  } else {
    child.kill("SIGKILL");
  }
  await Promise.race([exited, sleep(3_000)]);
  return false;
}

/**
 * 启动启用了 `e2e-harness` feature 的真实 Tauri 窗口二进制并建立 WebdriverIO standalone 会话。
 */
export async function launchTauriApp(
  options: LaunchTauriAppOptions = {},
): Promise<RunningTauriApp> {
  const binary = resolveTauriSmokeBinary();
  if (!fs.existsSync(binary)) {
    throw new Error(
      `未找到真窗测试二进制：${binary}。请先执行 \`bun run build:tauri-smoke\` 或设置 ZACH_AGENT_TAURI_BIN。`,
    );
  }

  const dataDir = options.dataDir ?? createIsolatedDataDir();
  const port = await allocateLoopbackPort();
  const outputLog: string[] = [];

  const child = spawn(binary, [], {
    cwd: REPO_ROOT,
    detached: process.platform !== "win32",
    env: {
      ...process.env,
      ZACH_AGENT_E2E_DATA_DIR: dataDir,
      TAURI_WEBDRIVER_PORT: String(port),
    },
    stdio: ["ignore", "pipe", "pipe"],
  });

  child.stdout?.on("data", (chunk: Buffer) => {
    outputLog.push(chunk.toString("utf-8"));
  });
  child.stderr?.on("data", (chunk: Buffer) => {
    outputLog.push(chunk.toString("utf-8"));
  });

  let browser: Browser | null = null;
  try {
    await waitForWebDriverReady(port, child, outputLog);
    browser = await remote({
      protocol: "http",
      hostname: "127.0.0.1",
      port,
      path: "/",
      logLevel: "error",
      connectionRetryTimeout: 30_000,
      connectionRetryCount: 3,
      capabilities: {
        browserName: "tauri",
      },
    });

    const session = browser;
    // 等待真实生产包前端挂载完成并注册运行期异常/CSP 违例探针。
    await session.waitUntil(
      async () =>
        session.execute(() => {
          const root = document.getElementById("root");
          return Boolean(root && root.childElementCount > 0);
        }),
      {
        timeout: 25_000,
        interval: 150,
        timeoutMsg: "真实 Tauri 窗口在 25 秒内未完成前端 #root 挂载",
      },
    );

    await session.execute(() => {
      const win = window as unknown as {
        __zachSmokeErrors?: RuntimeErrorRecord[];
        __zachSmokeProbeInstalled?: boolean;
      };
      if (win.__zachSmokeProbeInstalled) return;
      win.__zachSmokeProbeInstalled = true;
      win.__zachSmokeErrors = [];
      window.addEventListener("error", (event) => {
        win.__zachSmokeErrors?.push({
          kind: "error",
          message: event.message || String(event.error ?? "unknown error"),
        });
      });
      window.addEventListener("unhandledrejection", (event) => {
        win.__zachSmokeErrors?.push({
          kind: "unhandledrejection",
          message: String(event.reason ?? "unhandled rejection"),
        });
      });
      document.addEventListener("securitypolicyviolation", (event) => {
        win.__zachSmokeErrors?.push({
          kind: "csp",
          message: `${event.effectiveDirective}: ${event.blockedURI}`,
        });
      });
    });
  } catch (error) {
    if (browser) {
      await browser.deleteSession().catch(() => undefined);
    }
    await terminateProcessTree(child, 500);
    throw error;
  }

  let stopped = false;
  const activeBrowser = browser;

  return {
    browser: activeBrowser,
    dataDir,
    port,
    readRuntimeErrors: async () =>
      activeBrowser.execute(() => {
        const win = window as unknown as { __zachSmokeErrors?: RuntimeErrorRecord[] };
        return [...(win.__zachSmokeErrors ?? [])];
      }),
    saveScreenshot: async (label: string) => {
      fs.mkdirSync(SCREENSHOT_DIR, { recursive: true });
      const safe = label.replace(/[^a-zA-Z0-9._-]+/g, "-");
      const filePath = path.join(SCREENSHOT_DIR, `${safe}.png`);
      await activeBrowser.saveScreenshot(filePath);
      return filePath;
    },
    stop: async () => {
      if (stopped) {
        return { exitedGracefully: true };
      }
      stopped = true;
      try {
        // 先经 W3C closeWindow 触发真实 Tauri 窗口关闭与 RunEvent::Exit（回收 PTY 进程树）。
        await activeBrowser.closeWindow();
      } catch {
        // 窗口可能已在用例内关闭或不可达，继续会话清理与兜底退程。
      }
      try {
        await activeBrowser.deleteSession();
      } catch {
        // 进程随窗口关闭退出时 deleteSession 返回连接断开属于正常收尾。
      }
      const exitedGracefully = await terminateProcessTree(child, 6_000);
      return { exitedGracefully };
    },
  };
}
