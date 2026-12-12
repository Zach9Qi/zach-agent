// @vitest-environment node
// Tauri 2 IPC 模拟内核与 Rust 真后端契约对齐单测（T-111）。
import { describe, expect, it } from "vitest";

import type { SaveSecurityPolicyInput } from "@/types/ipc-policy";
import type {
  FlatModelPricingDto,
  ProviderPresetDto,
  RuntimeStatusDto,
  SaveProviderProfileInput,
} from "@/types/ipc-provider";
import type { TerminalSessionDto, TerminalShellsDto } from "@/types/ipc-terminal";

import GOLDEN from "./fixtures/session-ipc-golden.json";
import {
  createTauriMockCore,
  makeDefaultSecurityPolicy,
  makeDefaultTerminalShells,
  resolveAutoShellOption,
  validateBaseUrl,
} from "./tauri-mock-core";

const PRESETS = GOLDEN.runtimeStatus.providerPresets as ProviderPresetDto[];

function createMock(overrides?: Partial<Parameters<typeof createTauriMockCore>[0]>) {
  return createTauriMockCore({
    providerPresets: PRESETS,
    platform: "windows",
    apiKeyConfigured: true,
    ...overrides,
  });
}

function makeCustomSaveInput(
  overrides?: Partial<SaveProviderProfileInput>,
): SaveProviderProfileInput {
  return {
    id: "custom-gw",
    name: "自定义中转",
    preset: "custom",
    custom: {
      protocol: "anthropic_messages",
      baseUrl: "https://relay.example.com",
      authMode: "bearer",
    },
    maxOutputTokens: 8192,
    syncedModels: ["claude-sonnet-4-5"],
    customModels: [],
    modelOverrides: {},
    ...overrides,
  };
}

describe("tauri-mock-core 漂移 1：save_provider_profile 跨源密钥边界与 maxOutputTokens 校验", () => {
  it("同源归一化 URL（大小写/默认端口/路径变更）允许无新密钥更新并保留已存密钥", async () => {
    const core = createMock();
    const created = (await core.invoke("save_provider_profile", {
      input: makeCustomSaveInput({ apiKey: "sk-initial" }),
    })) as RuntimeStatusDto;
    expect(created.profiles.find((p) => p.id === "custom-gw")?.apiKeyConfigured).toBe(true);

    const updated = (await core.invoke("save_provider_profile", {
      input: makeCustomSaveInput({
        custom: {
          protocol: "anthropic_messages",
          baseUrl: "HTTPS://RELAY.EXAMPLE.COM:443/proxy/v2/",
          authMode: "bearer",
        },
      }),
    })) as RuntimeStatusDto;
    const saved = updated.profiles.find((p) => p.id === "custom-gw");
    expect(saved?.apiKeyConfigured).toBe(true);
    expect(saved?.baseUrl).toBe("HTTPS://RELAY.EXAMPLE.COM:443/proxy/v2");
  });

  it("更新已存 custom 配置修改 scheme/host/port 且未传新 apiKey 或 clearApiKey 时拒绝并保持旧状态不变", async () => {
    const core = createMock();
    await core.invoke("save_provider_profile", {
      input: makeCustomSaveInput({ apiKey: "sk-secret" }),
    });

    for (const crossOriginUrl of [
      "https://evil.example.com",
      "https://relay.example.com:8443",
      "http://relay.example.com",
    ]) {
      await expect(
        core.invoke("save_provider_profile", {
          input: makeCustomSaveInput({
            custom: {
              protocol: "anthropic_messages",
              baseUrl: crossOriginUrl,
              authMode: "bearer",
            },
          }),
        }),
      ).rejects.toMatchObject({ code: "INVALID_INPUT" });
    }
    expect(core.getStatus().profiles.find((p) => p.id === "custom-gw")?.baseUrl).toBe(
      "https://relay.example.com",
    );

    const withNewKey = (await core.invoke("save_provider_profile", {
      input: makeCustomSaveInput({
        custom: {
          protocol: "anthropic_messages",
          baseUrl: "https://new-host.example.com",
          authMode: "bearer",
        },
        apiKey: "sk-new-origin",
      }),
    })) as RuntimeStatusDto;
    expect(withNewKey.profiles.find((p) => p.id === "custom-gw")).toMatchObject({
      baseUrl: "https://new-host.example.com",
      apiKeyConfigured: true,
    });

    const withClear = (await core.invoke("save_provider_profile", {
      input: makeCustomSaveInput({
        custom: {
          protocol: "anthropic_messages",
          baseUrl: "https://cleared-host.example.com",
          authMode: "bearer",
        },
        clearApiKey: true,
      }),
    })) as RuntimeStatusDto;
    expect(withClear.profiles.find((p) => p.id === "custom-gw")).toMatchObject({
      baseUrl: "https://cleared-host.example.com",
      apiKeyConfigured: false,
    });
  });

  it("严格校验 maxOutputTokens 协议约束与合法整数范围，并校验 custom 协议互斥与 URL 非法形态", async () => {
    const core = createMock();

    // 非 anthropic_messages 协议传入非空 maxOutputTokens 必须拒绝，而非静默抹 null。
    await expect(
      core.invoke("save_provider_profile", {
        input: makeCustomSaveInput({
          id: "oai-chat",
          custom: { protocol: "openai_chat_completions", baseUrl: "https://gw.example.com" },
          maxOutputTokens: 4096,
        }),
      }),
    ).rejects.toMatchObject({ code: "INVALID_INPUT" });

    // anthropic_messages 协议非法范围或非整数必须拒绝。
    for (const badTokens of [0, -10, 1_000_001, 128.5, Number.NaN]) {
      await expect(
        core.invoke("save_provider_profile", {
          input: makeCustomSaveInput({ id: "ant-bad", maxOutputTokens: badTokens }),
        }),
      ).rejects.toMatchObject({ code: "INVALID_INPUT" });
    }

    // custom 协议专属字段互斥校验。
    await expect(
      core.invoke("save_provider_profile", {
        input: makeCustomSaveInput({
          id: "ant-usage",
          custom: {
            protocol: "anthropic_messages",
            baseUrl: "https://gw.example.com",
            includeUsage: true,
          },
        }),
      }),
    ).rejects.toMatchObject({ code: "INVALID_INPUT" });
    await expect(
      core.invoke("save_provider_profile", {
        input: makeCustomSaveInput({
          id: "chat-auth",
          custom: {
            protocol: "openai_chat_completions",
            baseUrl: "https://gw.example.com",
            authMode: "bearer",
          },
          maxOutputTokens: null,
        }),
      }),
    ).rejects.toMatchObject({ code: "INVALID_INPUT" });

    // validateBaseUrl 对齐 Rust：拦截查询串（含空 ?）、片段（含空 #）、反斜杠与内嵌凭据。
    for (const badUrl of [
      "https://api.example.com?key=1",
      "https://api.example.com?",
      "https://api.example.com#frag",
      "https://api.example.com#",
      "https://api.example.com\\path",
      "https://user:pass@api.example.com",
      "https:///v1",
      "ftp://api.example.com",
    ]) {
      expect(validateBaseUrl(badUrl)?.code, badUrl).toBe("INVALID_INPUT");
    }
    expect(validateBaseUrl("https://api.example.com/v1/")).toBeNull();
  });
});

describe("tauri-mock-core 漂移 2：save_security_policy、revoke_workspace_trust 与审批模式校验", () => {
  function basePolicyInput(
    overrides?: Partial<SaveSecurityPolicyInput>,
  ): SaveSecurityPolicyInput {
    const defaults = makeDefaultSecurityPolicy();
    return {
      defaultMode: defaults.defaultMode,
      protectedPaths: ["**/.env"],
      ...overrides,
    };
  }

  it("拦截未知/越权字段、非法 defaultMode 与控制字符 protectedPaths，合法规则去重归一并支持撤销信任", async () => {
    const core = createMock({
      securityPolicy: {
        workspaceTrust: {
          "C:\\work\\repo": {
            commandPrefixes: [{ shell: "gitBash", prefix: ["cargo", "test"] }],
            extraDirs: [{ canonicalDir: "/opt/data", access: "read" }],
            allowedTools: ["web_fetch"],
          },
        },
      },
      initialSessions: [
        {
          id: "sess-mode",
          title: "审批模式会话",
          model: "claude-sonnet-4-5",
          approvalMode: "auto_edit",
          createdAtMs: 1000,
          updatedAtMs: 1000,
          isActive: false,
        },
      ],
    });

    for (const forbidden of [
      { ...basePolicyInput(), workspaceTrust: {} },
      { ...basePolicyInput(), enableHighRiskCommandBaseline: false },
      { ...basePolicyInput(), builtinDefaults: {} },
      { ...basePolicyInput(), customRules: [] },
      { defaultMode: "invalid_mode", protectedPaths: ["**/.env"] },
      basePolicyInput({ protectedPaths: ["  "] }),
      basePolicyInput({ protectedPaths: ["**/.env\u0000"] }),
      basePolicyInput({ protectedPaths: ["**/.env\n"] }),
    ]) {
      await expect(
        core.invoke("save_security_policy", { input: forbidden }),
      ).rejects.toMatchObject({ code: "INVALID_INPUT" });
    }

    const saved = await core.invoke("save_security_policy", {
      input: basePolicyInput({
        defaultMode: "read_only",
        protectedPaths: [" **/.env ", "**/.env", "**/*.secret"],
      }),
    });
    expect(saved).toMatchObject({
      defaultMode: "read_only",
      protectedPaths: ["**/.env", "**/*.secret"],
    });

    await expect(
      core.invoke("revoke_workspace_trust", { input: { workspaceKey: "  ", target: { kind: "all" } } }),
    ).rejects.toMatchObject({ code: "INVALID_INPUT" });

    const afterPrefixRevoke = (await core.invoke("revoke_workspace_trust", {
      input: {
        workspaceKey: "C:\\work\\repo",
        target: { kind: "command_prefix", shell: "gitBash", prefix: ["cargo", "test"] },
      },
    })) as { workspaceTrust: Record<string, { commandPrefixes: unknown[]; extraDirs: unknown[]; allowedTools: string[] }> };
    expect(afterPrefixRevoke.workspaceTrust["C:\\work\\repo"]?.commandPrefixes).toEqual([]);
    expect(afterPrefixRevoke.workspaceTrust["C:\\work\\repo"]?.allowedTools).toEqual(["web_fetch"]);

    const afterAllRevoke = (await core.invoke("revoke_workspace_trust", {
      input: { workspaceKey: "C:\\work\\repo", target: { kind: "all" } },
    })) as { workspaceTrust: Record<string, unknown> };
    expect(afterAllRevoke.workspaceTrust["C:\\work\\repo"]).toBeUndefined();

    const updatedMode = await core.invoke("set_session_approval_mode", {
      input: { sessionId: "sess-mode", approvalMode: "full_auto" },
    });
    expect(updatedMode).toMatchObject({ id: "sess-mode", approvalMode: "full_auto" });

    const callbackId = core.transformCallback(() => {});
    await expect(
      core.invoke("send_message", {
        input: { sessionId: "sess-mode", content: "hi", approvalMode: "read_only" },
        onEvent: `__CHANNEL__:${callbackId}`,
      }),
    ).rejects.toMatchObject({ code: "INVALID_INPUT" });
  });
});

describe("tauri-mock-core 漂移 3：validateModelOverrides 严格对齐 FlatModelPricingDto 与边界校验", () => {
  it("拒绝 pricing 含 contextTiers 等未知字段、超长展示名/模型名与非法单价，合法覆写归一化 -0 后放行", async () => {
    const core = createMock();

    // 对齐 Rust FlatModelPricingDto #[serde(deny_unknown_fields)]：拒绝在覆写 pricing 中夹带 contextTiers。
    const pricingWithTiers = {
      inputPerMillion: 3,
      outputPerMillion: 15,
      contextTiers: [{ aboveInputTokens: 200_000, inputPerMillion: 6, outputPerMillion: 22.5 }],
    } as unknown as FlatModelPricingDto;

    await expect(
      core.invoke("save_provider_profile", {
        input: makeCustomSaveInput({
          apiKey: "sk-key",
          modelOverrides: {
            "claude-sonnet-4-5": { pricing: pricingWithTiers },
          },
        }),
      }),
    ).rejects.toMatchObject({ code: "INVALID_INPUT" });

    // 超长展示名（> 160）与超长模型名（> 128）与负单价均拒绝。
    await expect(
      core.invoke("save_provider_profile", {
        input: makeCustomSaveInput({
          apiKey: "sk-key",
          modelOverrides: {
            "claude-sonnet-4-5": { displayName: "A".repeat(161) },
          },
        }),
      }),
    ).rejects.toMatchObject({ code: "INVALID_INPUT" });

    await expect(
      core.invoke("save_provider_profile", {
        input: makeCustomSaveInput({
          apiKey: "sk-key",
          modelOverrides: {
            ["m".repeat(129)]: { contextWindow: 64_000 },
          },
        }),
      }),
    ).rejects.toMatchObject({ code: "INVALID_INPUT" });

    await expect(
      core.invoke("save_provider_profile", {
        input: makeCustomSaveInput({
          apiKey: "sk-key",
          modelOverrides: {
            "claude-sonnet-4-5": { pricing: { inputPerMillion: -1, outputPerMillion: 10 } },
          },
        }),
      }),
    ).rejects.toMatchObject({ code: "INVALID_INPUT" });

    // 合法覆写：-0 归一化为 0，且原型同名键（如 "toString"）不误报重复键，正常保存并反映到 resolvedModels。
    const saved = (await core.invoke("save_provider_profile", {
      input: makeCustomSaveInput({
        apiKey: "sk-key",
        syncedModels: ["claude-sonnet-4-5", "toString"],
        modelOverrides: {
          "claude-sonnet-4-5": {
            displayName: "  自定义 Sonnet  ",
            contextWindow: 500_000,
            maxOutputTokens: 32_000,
            pricing: { inputPerMillion: -0, outputPerMillion: 15, cacheReadPerMillion: 0.3 },
          },
          toString: { contextWindow: 64_000 },
        },
      }),
    })) as RuntimeStatusDto;
    const profile = saved.profiles.find((p) => p.id === "custom-gw");
    expect(Object.is(profile?.modelOverrides["claude-sonnet-4-5"]?.pricing?.inputPerMillion, 0)).toBe(
      true,
    );
    expect(profile?.modelOverrides["toString"]?.contextWindow).toBe(64_000);
    expect(profile?.resolvedModels["claude-sonnet-4-5"]).toMatchObject({
      displayName: "自定义 Sonnet",
      contextWindow: 500_000,
      maxOutputTokens: 32_000,
      pricing: { inputPerMillion: 0, outputPerMillion: 15, cacheReadPerMillion: 0.3 },
    });

    // 无定价模型清空与原值相同的 contextWindow 覆写后，仍应保留原有非覆写 displayName/maxOutputTokens 并回退 200k。
    const coreWithMeta = createMock({
      runtimeStatus: {
        ...saved,
        profiles: saved.profiles.map((p) =>
          p.id === "custom-gw"
            ? {
                ...p,
                modelOverrides: { toString: { contextWindow: 200_000 } },
                resolvedModels: {
                  ...p.resolvedModels,
                  toString: {
                    displayName: "Native ToString",
                    contextWindow: 200_000,
                    maxOutputTokens: 64_000,
                  },
                },
              }
            : p,
        ),
      },
    });
    const cleared = (await coreWithMeta.invoke("save_provider_profile", {
      input: makeCustomSaveInput({
        id: "custom-gw",
        syncedModels: ["claude-sonnet-4-5", "toString"],
        modelOverrides: {},
      }),
    })) as RuntimeStatusDto;
    expect(
      cleared.profiles.find((p) => p.id === "custom-gw")?.resolvedModels["toString"],
    ).toEqual({
      displayName: "Native ToString",
      contextWindow: 200_000,
      maxOutputTokens: 64_000,
    });
  });
});

describe("tauri-mock-core 漂移 4：terminal_create/resize 边界与 resolveAutoShellOption 契约", () => {
  it("terminal_create 拒绝相对路径/空白/UNC cwd 与 0 行列，合法路径与 shell 切换正常生效", async () => {
    const core = createMock({
      platform: "windows",
      invalidWorkspaces: ["C:\\missing-dir"],
    });

    for (const badCwd of [
      "relative/not-allowed",
      "./sub",
      "   ",
      "\\\\server\\share",
      "//host/share",
      "C:\\bad\u0000path",
      "\nC:\\Users\\demo",
      "C:\\Users\\demo\t",
      "C:\\missing-dir",
    ]) {
      await expect(
        core.invoke("terminal_create", { input: { cwd: badCwd } }),
        badCwd,
      ).rejects.toMatchObject({ code: "INVALID_INPUT" });
    }

    await expect(
      core.invoke("terminal_create", { input: { cols: 0, rows: 24 } }),
    ).rejects.toMatchObject({ code: "INVALID_INPUT" });

    // 切换 shell 偏好后，terminal_create 按 effective shell 创建终端。
    await core.invoke("set_terminal_shell", { input: { shell: "gitBash" } });
    const created = (await core.invoke("terminal_create", {
      input: { cwd: "C:\\Users\\demo\\project", cols: 96, rows: 28 },
    })) as TerminalSessionDto;
    expect(created).toMatchObject({
      shellKind: "gitBash",
      cwd: "C:\\Users\\demo\\project",
      cols: 96,
      rows: 28,
    });

    await expect(
      core.invoke("terminal_resize", {
        input: { terminalId: created.terminalId, cols: 0, rows: 28 },
      }),
    ).rejects.toMatchObject({ code: "INVALID_INPUT" });

    // 无可用 shell 时返回 INTERNAL_ERROR（对齐 pty_ops.rs:50-52）。
    const noShellCore = createMock({
      platform: "windows",
      terminalShells: { effective: null },
    });
    await expect(noShellCore.invoke("terminal_create", { input: {} })).rejects.toMatchObject({
      code: "INTERNAL_ERROR",
    });
  });

  it("resolveAutoShellOption 对齐 ADR-0022：Unix 自动为 /bin/sh（options 仅列 bash/zsh），Windows 优先 pwsh 再回退 5.1", () => {
    const macShells: TerminalShellsDto = makeDefaultTerminalShells("macos");
    expect(macShells.options.map((o) => o.id)).toEqual(["bash", "zsh"]);
    expect(macShells.effective).toMatchObject({ id: "sh", label: "/bin/sh", path: "/bin/sh" });
    expect(resolveAutoShellOption("linux", macShells.options)).toMatchObject({
      id: "sh",
      path: "/bin/sh",
    });

    const winNoPwsh = makeDefaultTerminalShells("windows", {
      options: [
        {
          id: "pwsh",
          label: "PowerShell 7",
          syntax: "powerShell",
          available: false,
          path: null,
        },
        {
          id: "windowsPowerShell",
          label: "Windows PowerShell 5.1",
          syntax: "powerShell",
          available: true,
          path: "C:\\Windows\\System32\\WindowsPowerShell\\v1.0\\powershell.exe",
        },
      ],
    });
    expect(winNoPwsh.effective?.id).toBe("windowsPowerShell");
  });
});
