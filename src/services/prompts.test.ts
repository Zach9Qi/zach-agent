import { afterEach, describe, expect, it, vi } from "vitest";

import {
  deletePromptAsset,
  getPromptAssetsSnapshot,
  importSkillDirectory,
  openPromptAssetsDir,
  savePromptAsset,
  updatePromptSettings,
} from "./prompts";

interface TauriTestWindow extends Window {
  isTauri?: boolean;
  __TAURI_INTERNALS__?: {
    invoke: (cmd: string, args?: unknown) => Promise<unknown>;
    metadata: {
      currentWindow: { label: string };
      currentWebview: { label: string; windowLabel: string };
    };
  };
}

function installDesktop(invoke: (cmd: string, args?: unknown) => Promise<unknown>) {
  const win = window as TauriTestWindow;
  win.isTauri = true;
  win.__TAURI_INTERNALS__ = {
    invoke,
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
});

describe("prompts IPC 服务封装", () => {
  it("非桌面预览环境调用提示词资产与设置命令均抛出浏览器预览限制错误", async () => {
    const previewErr = { code: "INTERNAL_ERROR", message: expect.stringContaining("浏览器预览模式") };
    await expect(getPromptAssetsSnapshot()).rejects.toMatchObject(previewErr);
    await expect(savePromptAsset({ kind: "profile", enabled: true, body: "hi" })).rejects.toMatchObject(previewErr);
    await expect(deletePromptAsset({ kind: "profile" })).rejects.toMatchObject(previewErr);
    await expect(importSkillDirectory({ sourceDir: "/tmp/skill" })).rejects.toMatchObject(previewErr);
    await expect(updatePromptSettings({ externalInstructionsEnabled: true })).rejects.toMatchObject(previewErr);
    await expect(openPromptAssetsDir({ kind: "root" })).rejects.toMatchObject(previewErr);
  });

  it("桌面端将 6 项新增命令与输入包装通过 invoke 发送并归一化 CONFLICT 错误", async () => {
    const invoke = vi.fn().mockImplementation(async (cmd: string) => {
      if (cmd === "import_skill_directory") {
        throw { code: "CONFLICT", message: "技能已存在", retryable: false };
      }
      if (cmd === "update_prompt_settings") {
        return { externalInstructionsEnabled: false };
      }
      if (cmd === "open_prompt_assets_dir") {
        return undefined;
      }
      return {
        workspaceTrusted: false,
        settings: { externalInstructionsEnabled: true },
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
    await expect(updatePromptSettings({ defaultPresetId: null, externalInstructionsEnabled: false })).resolves.toEqual({
      externalInstructionsEnabled: false,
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
      ["update_prompt_settings", { input: { defaultPresetId: null, externalInstructionsEnabled: false } }],
      ["open_prompt_assets_dir", { input: { kind: "templates" } }],
      ["import_skill_directory", { input: { sourceDir: "/tmp/my-skill", overwrite: false } }],
    ]);
  });
});
