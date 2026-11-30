import type { Page } from "@playwright/test";

import type { AppInfo } from "../src/types/app-info";

export type CommandOutcome<T> =
  | { ok: true; value: T }
  | { ok: false; error: string };

export interface TauriMockHandlers {
  app_info?: CommandOutcome<AppInfo>;
}

interface TauriMockWindow extends Window {
  __TAURI_INTERNALS__?: {
    invoke: (cmd: string, args?: unknown) => Promise<unknown>;
    metadata: {
      currentWindow: { label: string };
      currentWebview: { label: string; windowLabel: string };
    };
  };
  __ZACH_E2E_INVOKES__?: string[];
}

// 在页面加载前注入 Tauri 2 内部 IPC 桥接替身，让 @tauri-apps/api/core 的 invoke 走真实调用链，
// 无需在产品源码里加入测试分支。
export async function installTauriMock(page: Page, handlers: TauriMockHandlers): Promise<void> {
  await page.addInitScript((mockHandlers: Record<string, CommandOutcome<unknown> | undefined>) => {
    const win = window as TauriMockWindow;
    const calls: string[] = [];
    win.__ZACH_E2E_INVOKES__ = calls;
    win.__TAURI_INTERNALS__ = {
      invoke(cmd: string): Promise<unknown> {
        calls.push(cmd);
        const outcome = mockHandlers[cmd];
        if (!outcome) {
          return Promise.reject(`未配置测试替身的 Tauri 命令：${cmd}`);
        }
        if (outcome.ok) {
          return Promise.resolve(outcome.value);
        }
        return Promise.reject(outcome.error);
      },
      metadata: {
        currentWindow: { label: "main" },
        currentWebview: { label: "main", windowLabel: "main" },
      },
    };
  }, handlers as Record<string, CommandOutcome<unknown> | undefined>);
}

export async function readInvokedCommands(page: Page): Promise<string[]> {
  return page.evaluate(() => {
    const win = window as TauriMockWindow;
    return [...(win.__ZACH_E2E_INVOKES__ ?? [])];
  });
}
