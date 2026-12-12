import { spawnSync } from "node:child_process";
import fs from "node:fs";
import path from "node:path";
import { fileURLToPath } from "node:url";

import { afterEach, describe, expect, it } from "vitest";
import type { Browser } from "webdriverio";

import {
  createIsolatedDataDir,
  launchTauriApp,
  removeIsolatedDataDir,
  resolveTauriSmokeBinary,
  type RunningTauriApp,
} from "./app-harness";
import {
  type LocalAnthropicMockServer,
  startLocalAnthropicMockServer,
} from "./mock-sse-server";

const REPO_ROOT = path.resolve(path.dirname(fileURLToPath(import.meta.url)), "..");
const TEST_API_KEY = "sk-ant-tauri-smoke-secret-9988";
const TEST_MODEL_ID = "claude-sonnet-4-5";
const MOCK_REPLY_TEXT = "真实窗口已贯通：TAURI_SMOKE_ROUNDTRIP_OK";

function readExpectedShellVersion(): string {
  const cargoToml = fs.readFileSync(path.join(REPO_ROOT, "src-tauri", "Cargo.toml"), "utf-8");
  const match = cargoToml.match(/^version\s*=\s*"([^"]+)"/m);
  if (!match?.[1]) {
    throw new Error("无法从 src-tauri/Cargo.toml 读取壳层版本号");
  }
  return match[1];
}

function isProductionTauriUrl(url: string): boolean {
  return (
    url.startsWith("http://tauri.localhost/") ||
    url.startsWith("https://tauri.localhost/") ||
    url.startsWith("tauri://localhost/")
  );
}

async function waitForVisible(
  browser: Browser,
  selector: string,
  timeout = 15_000,
): Promise<ReturnType<Browser["$"]>> {
  const el = browser.$(selector);
  await el.waitForDisplayed({ timeout });
  return el;
}

async function clickButtonByText(browser: Browser, exactText: string, timeout = 15_000): Promise<void> {
  const xpath = `//button[normalize-space(.)=${JSON.stringify(exactText)}]`;
  const btn = await waitForVisible(browser, xpath, timeout);
  await btn.click();
}

async function fillLabeledInput(
  browser: Browser,
  labelText: string,
  value: string,
): Promise<void> {
  await browser.waitUntil(
    async () =>
      browser.execute((text: string) => {
        const labels = Array.from(document.querySelectorAll("label"));
        const match = labels.find((l) => (l.textContent ?? "").trim() === text);
        if (!match) return false;
        const forId = match.getAttribute("for");
        const input = forId ? document.getElementById(forId) : match.querySelector("input, textarea");
        return input instanceof HTMLInputElement || input instanceof HTMLTextAreaElement;
      }, labelText),
    { timeout: 10_000, timeoutMsg: `未找到标签为「${labelText}」的输入框` },
  );

  // 通过原生 value setter + input 事件驱动 React 19 受控输入框，兼顾长文本与 URL 输入稳定性。
  const applied = await browser.execute(
    (text: string, nextVal: string) => {
      const labels = Array.from(document.querySelectorAll("label"));
      const match = labels.find((l) => (l.textContent ?? "").trim() === text);
      if (!match) return false;
      const forId = match.getAttribute("for");
      const target = forId ? document.getElementById(forId) : match.querySelector("input, textarea");
      if (!(target instanceof HTMLInputElement || target instanceof HTMLTextAreaElement)) {
        return false;
      }
      const proto =
        target instanceof HTMLTextAreaElement
          ? HTMLTextAreaElement.prototype
          : HTMLInputElement.prototype;
      const setter = Object.getOwnPropertyDescriptor(proto, "value")?.set;
      if (!setter) return false;
      target.focus();
      setter.call(target, nextVal);
      target.dispatchEvent(new Event("input", { bubbles: true }));
      target.dispatchEvent(new Event("change", { bubbles: true }));
      return target.value === nextVal;
    },
    labelText,
    value,
  );
  expect(applied, `写入「${labelText}」输入框失败`).toBe(true);
}

async function selectLabeledOption(
  browser: Browser,
  labelText: string,
  optionText: string,
): Promise<void> {
  const triggerSelector = await browser.execute((text: string) => {
    const labels = Array.from(document.querySelectorAll("label"));
    const match = labels.find((l) => (l.textContent ?? "").trim() === text);
    const id = match?.getAttribute("for");
    return id ? `#${CSS.escape(id)}` : null;
  }, labelText);
  expect(triggerSelector, `未找到标签「${labelText}」关联的 Select 触发器`).toBeTruthy();

  const trigger = await waitForVisible(browser, triggerSelector ?? "");
  await trigger.click();

  const optionXpath = `//*[@role="option"][normalize-space(.)=${JSON.stringify(optionText)}]`;
  const option = await waitForVisible(browser, optionXpath, 10_000);
  await option.click();
}

describe("真实 Tauri 桌面窗口端到端 Smoke（D-001）", () => {
  const activeApps: RunningTauriApp[] = [];
  const tempDirs: string[] = [];
  const mockServers: LocalAnthropicMockServer[] = [];

  async function runWithFailureScreenshot<T>(
    label: string,
    getApp: () => RunningTauriApp | null,
    fn: () => Promise<T>,
  ): Promise<T> {
    try {
      return await fn();
    } catch (error) {
      const app = getApp();
      if (app) {
        await app.saveScreenshot(label).catch(() => undefined);
      }
      throw error;
    }
  }

  afterEach(async () => {
    while (activeApps.length > 0) {
      const app = activeApps.pop();
      if (app) {
        await app.stop().catch(() => undefined);
      }
    }
    while (mockServers.length > 0) {
      const server = mockServers.pop();
      if (server) {
        await server.close().catch(() => undefined);
      }
    }
    while (tempDirs.length > 0) {
      const dir = tempDirs.pop();
      if (dir) {
        await removeIsolatedDataDir(dir);
      }
    }
  });

  it("生产 dist/ 在真实 CSP 与 tauri.localhost 下冷启动，真实 app_info IPC 贯通且 localStorage 零密钥", async () => {
    const dataDir = createIsolatedDataDir();
    tempDirs.push(dataDir);
    let currentApp: RunningTauriApp | null = null;

    await runWithFailureScreenshot(
      "01-cold-start-ipc",
      () => currentApp,
      async () => {
        const app = await launchTauriApp({ dataDir });
        currentApp = app;
        activeApps.push(app);
        const { browser } = app;

        const currentUrl = await browser.getUrl();
        expect(isProductionTauriUrl(currentUrl), `期望加载嵌入的生产 dist/，实际 URL：${currentUrl}`).toBe(
          true,
        );

        await waitForVisible(browser, 'nav[aria-label="侧栏"]');
        await waitForVisible(browser, "header[data-tauri-drag-region]");
        await waitForVisible(browser, "main");
        await waitForVisible(browser, '//h1[normalize-space(.)="尚未配置模型连接"]');

        await clickButtonByText(browser, "设置");
        await waitForVisible(browser, 'nav[aria-label="设置导航"]');

        const aboutTab = await waitForVisible(browser, '//*[@role="tab"][normalize-space(.)="关于"]');
        await aboutTab.click();
        await waitForVisible(browser, '//h1[normalize-space(.)="关于"]');

        const expectedVersion = readExpectedShellVersion();
        await browser.waitUntil(
          async () => {
            const text = await browser.execute(() => document.body.innerText);
            return text.includes(`v${expectedVersion}`) && text.includes("agent-core");
          },
          {
            timeout: 10_000,
            timeoutMsg: `设置「关于」页未展示真实 app_info 版本 v${expectedVersion}`,
          },
        );

        const localStorageDump = await browser.execute(() => {
          const out: Array<[string, string]> = [];
          for (let i = 0; i < window.localStorage.length; i += 1) {
            const key = window.localStorage.key(i);
            if (key !== null) {
              out.push([key, window.localStorage.getItem(key) ?? ""]);
            }
          }
          return out;
        });
        expect(JSON.stringify(localStorageDump)).not.toMatch(/sk-|api[_-]?key|secret/i);
        expect(await app.readRuntimeErrors()).toEqual([]);

        // 负向安全边界：未设置 ZACH_AGENT_E2E_DATA_DIR 时，e2e-harness 二进制必须拒绝启动而不回落宿主机目录。
        const envWithoutDataDir: NodeJS.ProcessEnv = { ...process.env };
        delete envWithoutDataDir.ZACH_AGENT_E2E_DATA_DIR;
        delete envWithoutDataDir.TAURI_WEBDRIVER_PORT;
        const rejectRun = spawnSync(resolveTauriSmokeBinary(), [], {
          cwd: REPO_ROOT,
          env: envWithoutDataDir,
          encoding: "utf-8",
          timeout: 15_000,
        });
        expect(rejectRun.status).not.toBe(0);
        expect(`${rejectRun.stdout}\n${rejectRun.stderr}`).toContain("ZACH_AGENT_E2E_DATA_DIR");
      },
    );
  });

  it("真实 UI 配置自定义服务商、本地 Mock SSE 流式对话与 SQLite/凭据跨进程重启恢复", async () => {
    const mockServer = await startLocalAnthropicMockServer({
      modelId: TEST_MODEL_ID,
      replyText: MOCK_REPLY_TEXT,
    });
    mockServers.push(mockServer);

    const sharedDataDir = createIsolatedDataDir();
    tempDirs.push(sharedDataDir);
    let currentApp: RunningTauriApp | null = null;

    await runWithFailureScreenshot(
      "02-chat-and-sqlite-restart",
      () => currentApp,
      async () => {
        // 第 1 次启动：配置自定义服务商并完成真实对话。
        const firstApp = await launchTauriApp({ dataDir: sharedDataDir });
        currentApp = firstApp;
        activeApps.push(firstApp);
        const { browser } = firstApp;

        await clickButtonByText(browser, "前往设置");
        await waitForVisible(browser, 'nav[aria-label="设置导航"]');

        const plazaTab = await waitForVisible(browser, '//*[@role="tab"][normalize-space(.)="模型广场"]');
        await plazaTab.click();
        await waitForVisible(browser, '//h1[normalize-space(.)="模型广场"]');

        const dialogXpath = '//*[@role="dialog"][.//h2[normalize-space(.)="添加服务商"]]';
        await clickButtonByText(browser, "添加服务商");
        await waitForVisible(browser, dialogXpath);

        await selectLabeledOption(browser, "服务商", "自定义");
        await fillLabeledInput(browser, "配置名称", "真窗测试网关");
        await fillLabeledInput(browser, "Base URL", mockServer.baseUrl);
        await fillLabeledInput(browser, "API 密钥", TEST_API_KEY);
        await clickButtonByText(browser, "保存配置");

        // 等待对话框卸载、Mock 服务收到 /v1/models 且前端收到 refresh_provider_models 落盘后的同步完成反馈。
        await browser.waitUntil(
          async () => {
            const dialogs = await browser.$$(dialogXpath);
            const synced = mockServer.requests.some(
              (r) => r.method === "GET" && r.url.startsWith("/v1/models"),
            );
            const statusReady = await browser.execute(() =>
              Array.from(document.querySelectorAll('[role="status"]')).some((el) =>
                (el.textContent ?? "").includes("已同步 1 个模型"),
              ),
            );
            return dialogs.length === 0 && synced && statusReady;
          },
          { timeout: 15_000, timeoutMsg: "保存配置后未完成自动模型同步与状态落盘" },
        );

        const backBtn = await waitForVisible(browser, 'button[aria-label="返回对话"]');
        await backBtn.click();
        await waitForVisible(browser, 'nav[aria-label="侧栏"]');
        await waitForVisible(browser, `button[aria-label*="模型配置：${TEST_MODEL_ID}"]`);
        await waitForVisible(browser, "textarea");

        const userPrompt = "请验证真实窗口端到端闭环";
        const textarea = await waitForVisible(browser, "textarea");
        await browser.execute((promptText: string) => {
          const el = document.querySelector("textarea");
          if (!(el instanceof HTMLTextAreaElement)) return;
          const setter = Object.getOwnPropertyDescriptor(HTMLTextAreaElement.prototype, "value")?.set;
          if (!setter) return;
          el.focus();
          setter.call(el, promptText);
          el.dispatchEvent(new Event("input", { bubbles: true }));
        }, userPrompt);
        expect(await textarea.getValue()).toBe(userPrompt);

        const sendBtn = await waitForVisible(browser, 'button[aria-label="发送"]');
        await sendBtn.click();

        await browser.waitUntil(
          async () => {
            const state = await browser.execute((expectedReply: string) => {
              const hasReply = document.body.innerText.includes(expectedReply);
              const stopping = document.querySelector('button[aria-label="停止生成"]') !== null;
              const sendReady = document.querySelector('button[aria-label="发送"]') !== null;
              return hasReply && !stopping && sendReady;
            }, MOCK_REPLY_TEXT);
            return state;
          },
          {
            timeout: 20_000,
            timeoutMsg: "未在真实对话流中收到本地 Mock SSE 回复并等到 run_finished 落盘完成",
          },
        );

        const messageReq = mockServer.requests.find(
          (r) => r.method === "POST" && r.url.startsWith("/v1/messages"),
        );
        expect(messageReq, "本地 Mock 服务必须收到真实 Rust 发出的 /v1/messages 请求").toBeDefined();
        expect(messageReq?.apiKeyHeader).toBe(TEST_API_KEY);
        expect(messageReq?.bodyText).toContain(userPrompt);

        // 核验隔离目录内真实 SQLite 与测试凭据文件均已落盘，且 localStorage 绝无密钥。
        expect(fs.existsSync(path.join(sharedDataDir, "data", "zach-agent.sqlite"))).toBe(true);
        expect(fs.existsSync(path.join(sharedDataDir, "credentials.json"))).toBe(true);
        const firstRunStorage = await browser.execute(() => JSON.stringify(window.localStorage));
        expect(firstRunStorage).not.toContain(TEST_API_KEY);
        expect(await firstApp.readRuntimeErrors()).toEqual([]);

        // 关闭第 1 次应用进程，复用同一隔离目录重启验证真实持久化恢复。
        const firstStop = await firstApp.stop();
        activeApps.pop();
        currentApp = null;
        expect(firstStop.exitedGracefully, "第 1 轮应用关闭时应正常退出而非超时强杀").toBe(true);

        const restartedApp = await launchTauriApp({ dataDir: sharedDataDir });
        currentApp = restartedApp;
        activeApps.push(restartedApp);
        const restartedBrowser = restartedApp.browser;

        await waitForVisible(restartedBrowser, 'nav[aria-label="侧栏"]');
        await restartedBrowser.waitUntil(
          async () => {
            const text = await restartedBrowser.execute(() => {
              const sidebar = document.querySelector('nav[aria-label="侧栏"]');
              return sidebar?.textContent ?? "";
            });
            return text.includes(userPrompt.slice(0, 8));
          },
          { timeout: 15_000, timeoutMsg: "重启后左侧会话列表未从 SQLite 恢复上一轮会话" },
        );

        // 确认重启后未回落“尚未配置模型连接/API 密钥”状态，且点击历史会话可还原完整问答正文。
        const missingKeyHeadings = await restartedBrowser.$$(
          '//h1[normalize-space(.)="尚未配置模型连接" or normalize-space(.)="尚未配置 API 密钥"]',
        );
        expect(missingKeyHeadings).toHaveLength(0);

        const sessionBtn = await waitForVisible(
          restartedBrowser,
          `//nav[@aria-label="侧栏"]//button[contains(., ${JSON.stringify(userPrompt.slice(0, 8))})]`,
        );
        await sessionBtn.click();

        await restartedBrowser.waitUntil(
          async () => {
            const mainText = await restartedBrowser.execute(
              () => document.querySelector("main")?.innerText ?? "",
            );
            return mainText.includes(userPrompt) && mainText.includes(MOCK_REPLY_TEXT);
          },
          { timeout: 15_000, timeoutMsg: "重启后点击历史会话未从 SQLite 完整恢复对话正文" },
        );
        expect(await restartedApp.readRuntimeErrors()).toEqual([]);
      },
    );
  });

  it("真实右侧内置终端（真 PTY + xterm.js）打开并执行命令回显", async () => {
    const dataDir = createIsolatedDataDir();
    tempDirs.push(dataDir);
    let currentApp: RunningTauriApp | null = null;

    await runWithFailureScreenshot(
      "03-real-pty-terminal",
      () => currentApp,
      async () => {
        const app = await launchTauriApp({ dataDir });
        currentApp = app;
        activeApps.push(app);
        const { browser } = app;

        const toggleBtn = await waitForVisible(browser, 'button[aria-label="展开右侧面板"]');
        await toggleBtn.click();
        await waitForVisible(browser, "[data-right-pane]");

        // 展开右侧终端面板时若未自动创建终端，则点击“新建终端”。
        const viewportReady = await browser
          .waitUntil(
            async () => {
              const viewports = await browser.$$("[data-terminal-viewport]");
              if (viewports.length > 0) return true;
              const createBtns = await browser.$$('//button[normalize-space(.)="新建终端"]');
              const firstCreateBtn = createBtns[0];
              if (firstCreateBtn && (await firstCreateBtn.isDisplayed())) {
                await firstCreateBtn.click();
              }
              return false;
            },
            { timeout: 20_000, interval: 250, timeoutMsg: "右侧真 PTY 终端未在 20 秒内挂载" },
          )
          .catch(() => false);
        expect(viewportReady).toBe(true);

        const xtermInput = browser.$("[data-terminal-viewport] .xterm-helper-textarea");
        await xtermInput.waitForExist({ timeout: 10_000 });
        const viewport = await waitForVisible(browser, "[data-terminal-viewport]");
        await viewport.click();

        // 等待 shell 初始化完成首屏输出后再发送命令，避免冷启动丢首字符。
        await browser.waitUntil(
          async () => {
            const content = await browser.execute(() => {
              const rows = document.querySelector("[data-terminal-viewport] .xterm-rows");
              return (rows?.textContent ?? "").trim().length > 0;
            });
            return content;
          },
          { timeout: 15_000, interval: 200, timeoutMsg: "真 PTY 终端未在 15 秒内渲染 shell 提示符" },
        );

        const marker = "ZACH_PTY_SMOKE_7741";
        await xtermInput.addValue(`echo ${marker}`);
        await browser.keys("Enter");

        await browser.waitUntil(
          async () => {
            const lines = await browser.execute(() => {
              const rowEls = Array.from(
                document.querySelectorAll("[data-terminal-viewport] .xterm-rows > div"),
              );
              return rowEls.map((el) => (el.textContent ?? "").trim());
            });
            return lines.some((line) => line === marker);
          },
          {
            timeout: 15_000,
            interval: 200,
            timeoutMsg: `真 PTY 终端未输出独立结果行 ${marker}`,
          },
        );
        expect(await app.readRuntimeErrors()).toEqual([]);

        // 显式关闭真窗，验证 RunEvent::Exit -> shutdown_terminals() 回收活跃 PTY 进程树且不超时强杀。
        const stopResult = await app.stop();
        activeApps.pop();
        currentApp = null;
        expect(
          stopResult.exitedGracefully,
          "关闭含活跃真 PTY 的主窗口后进程须在宽限期内优雅退出，不得触发强杀兜底",
        ).toBe(true);
      },
    );
  });

  it("真实无边框窗体最大化/还原控制生效，且 window.open 导航拦截不弹出新窗口", async () => {
    const dataDir = createIsolatedDataDir();
    tempDirs.push(dataDir);
    let currentApp: RunningTauriApp | null = null;

    await runWithFailureScreenshot(
      "04-window-chrome-and-nav-guard",
      () => currentApp,
      async () => {
        const app = await launchTauriApp({ dataDir });
        currentApp = app;
        activeApps.push(app);
        const { browser } = app;

        const initialUrl = await browser.getUrl();
        const initialRect = await browser.getWindowRect();
        expect(initialRect.width).toBeGreaterThanOrEqual(800);
        expect(initialRect.height).toBeGreaterThanOrEqual(500);

        if (process.platform === "win32") {
          const maxBtn = await waitForVisible(browser, 'button[aria-label="最大化"]');
          await maxBtn.click();

          const restoreBtn = await waitForVisible(browser, 'button[aria-label="还原"]', 10_000);
          await browser.waitUntil(
            async () => {
              const rect = await browser.getWindowRect();
              return rect.width > initialRect.width || rect.height > initialRect.height;
            },
            { timeout: 10_000, timeoutMsg: "点击最大化后窗口至少一维应严格扩大" },
          );
          const maximizedRect = await browser.getWindowRect();

          await restoreBtn.click();
          await waitForVisible(browser, 'button[aria-label="最大化"]', 10_000);
          await browser.waitUntil(
            async () => {
              const rect = await browser.getWindowRect();
              return rect.width < maximizedRect.width || rect.height < maximizedRect.height;
            },
            { timeout: 10_000, timeoutMsg: "点击还原后窗口尺寸应从最大化态收缩恢复" },
          );
        }

        // 纵深防御：WebView 内 window.open 必须被 on_new_window(Deny) 阻断，不产生新窗口且不跳离应用来源。
        await browser.execute(() => {
          window.open("https://example.com", "_blank");
        });
        const handles = await browser.getWindowHandles();
        expect(handles).toHaveLength(1);
        expect(await browser.getUrl()).toBe(initialUrl);
        expect(await app.readRuntimeErrors()).toEqual([]);
      },
    );
  });
});
