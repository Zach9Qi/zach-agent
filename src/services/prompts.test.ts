import { afterEach, describe, expect, it, vi } from "vitest";

import {
  deletePromptAsset,
  getPromptAssetsSnapshot,
  importSkillDirectory,
  openPromptAssetsDir,
  pickSkillDirectory,
  savePromptAsset,
  updatePromptSettings,
  watchSkillDirectoryDrops,
} from "./prompts";

type TauriTestWindow = Omit<Window, "__TAURI_EVENT_PLUGIN_INTERNALS__"> & {
  isTauri?: boolean;
  __TAURI_EVENT_PLUGIN_INTERNALS__?: {
    unregisterListener: (event: string, eventId: number) => void;
  };
  __TAURI_INTERNALS__?: {
    invoke: (cmd: string, args?: Record<string, unknown>) => Promise<unknown>;
    transformCallback?: () => number;
    unregisterCallback?: () => void;
    metadata: {
      currentWindow: { label: string };
      currentWebview: { label: string; windowLabel: string };
    };
  };
};

function installDesktop(invoke: (cmd: string, args?: Record<string, unknown>) => Promise<unknown>) {
  const win = window as TauriTestWindow;
  win.isTauri = true;
  win.__TAURI_INTERNALS__ = {
    invoke,
    transformCallback: () => 1,
    unregisterCallback: () => undefined,
    metadata: {
      currentWindow: { label: "main" },
      currentWebview: { label: "main", windowLabel: "main" },
    },
  };
}

afterEach(() => {
  const win = window as TauriTestWindow;
  delete win.isTauri;
  delete win.__TAURI_INTERNALS__;
  delete win.__TAURI_EVENT_PLUGIN_INTERNALS__;
});

describe("prompts IPC 服务封装", () => {
  it("非桌面预览环境调用提示词资产与设置命令均抛出浏览器预览限制错误", async () => {
    const previewErr = { code: "INTERNAL_ERROR", message: expect.stringContaining("浏览器预览模式") };
    await expect(getPromptAssetsSnapshot()).rejects.toMatchObject(previewErr);
    await expect(savePromptAsset({ kind: "profile", enabled: true, body: "hi" })).rejects.toMatchObject(previewErr);
    await expect(deletePromptAsset({ kind: "profile" })).rejects.toMatchObject(previewErr);
    await expect(importSkillDirectory({ sourceDir: "/tmp/skill" })).rejects.toMatchObject(previewErr);
    await expect(updatePromptSettings({ externalInstructionsEnabled: true, extendedPromptCacheTtl: false })).rejects.toMatchObject(previewErr);
    await expect(openPromptAssetsDir({ kind: "root" })).rejects.toMatchObject(previewErr);
  });

  it("桌面端将 6 项新增命令与输入包装通过 invoke 发送并归一化 CONFLICT 错误", async () => {
    const invoke = vi.fn().mockImplementation(async (cmd: string) => {
      if (cmd === "import_skill_directory") {
        throw { code: "CONFLICT", message: "技能已存在", retryable: false };
      }
      if (cmd === "update_prompt_settings") {
        return { externalInstructionsEnabled: false, extendedPromptCacheTtl: true };
      }
      if (cmd === "open_prompt_assets_dir") {
        return undefined;
      }
      return {
        workspaceTrusted: false,
        settings: { externalInstructionsEnabled: true, extendedPromptCacheTtl: false },
        presets: [],
        rules: [],
        skills: [],
        templates: [],
        diagnostics: [],
      };
    });
    installDesktop(invoke);

    await getPromptAssetsSnapshot({ workspaceRoot: "/repo" });
    await savePromptAsset({
      kind: "template",
      id: "review",
      title: "审查",
      description: "代码审查",
      args: [{ name: "scope", required: true }],
      body: "请审查 {{scope}}",
    });
    await deletePromptAsset({ kind: "template", id: "review", scope: "global" });
    await expect(
      updatePromptSettings({ defaultPresetId: null, externalInstructionsEnabled: false, extendedPromptCacheTtl: true }),
    ).resolves.toEqual({
      externalInstructionsEnabled: false,
      extendedPromptCacheTtl: true,
    });
    await expect(openPromptAssetsDir({ kind: "templates" })).resolves.toBeUndefined();
    await expect(importSkillDirectory({ sourceDir: "/tmp/my-skill", overwrite: false })).rejects.toMatchObject({
      code: "CONFLICT",
      message: "技能已存在",
      retryable: false,
    });

    expect(invoke.mock.calls.map(([cmd, args]) => [cmd, args])).toEqual([
      ["get_prompt_assets_snapshot", { input: { workspaceRoot: "/repo" } }],
      [
        "save_prompt_asset",
        {
          input: {
            kind: "template",
            id: "review",
            title: "审查",
            description: "代码审查",
            args: [{ name: "scope", required: true }],
            body: "请审查 {{scope}}",
          },
        },
      ],
      ["delete_prompt_asset", { input: { kind: "template", id: "review", scope: "global" } }],
      ["update_prompt_settings", { input: { defaultPresetId: null, externalInstructionsEnabled: false, extendedPromptCacheTtl: true } }],
      ["open_prompt_assets_dir", { input: { kind: "templates" } }],
      ["import_skill_directory", { input: { sourceDir: "/tmp/my-skill", overwrite: false } }],
    ]);
  });

  it("pickSkillDirectory 区分浏览器预览与桌面端路径选择，watchSkillDirectoryDrops 在竞态中止时清理全部监听", async () => {
    await expect(pickSkillDirectory()).resolves.toBeNull();

    const listeners = new Map<string, number>();
    const unregistered: string[] = [];
    const gate: { release?: () => void } = {};
    let nextEvId = 1;

    const invoke = vi.fn((cmd: string, args: Record<string, unknown> = {}) => {
      if (cmd === "plugin:dialog|open") {
        return Promise.resolve("/tmp/custom-skill");
      }
      if (cmd === "plugin:event|listen") {
        const ev = String(args.event);
        const evId = nextEvId++;
        listeners.set(ev, evId);
        if (ev === "tauri://drag-leave") {
          return new Promise<number>((resolve) => {
            gate.release = () => resolve(evId);
          });
        }
        return Promise.resolve(evId);
      }
      if (cmd === "plugin:event|unlisten") {
        listeners.delete(String(args.event));
      }
      return Promise.resolve(undefined);
    });
    installDesktop(invoke);
    (window as TauriTestWindow).__TAURI_EVENT_PLUGIN_INTERNALS__ = {
      unregisterListener(ev) {
        unregistered.push(ev);
      },
    };

    await expect(pickSkillDirectory()).resolves.toBe("/tmp/custom-skill");

    const controller = new AbortController();
    const pending = watchSkillDirectoryDrops({ signal: controller.signal, onEvent: vi.fn() });
    await vi.waitFor(() => expect(gate.release).toBeTypeOf("function"));
    controller.abort();
    gate.release?.();
    await pending;
    expect(unregistered).toHaveLength(4);
    expect(listeners.size).toBe(0);
  });
});
