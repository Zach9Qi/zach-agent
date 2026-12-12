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

describe("tauri-mock-core 漂移 2：save_security_policy 防绕过校验", () => {
  function basePolicyInput(
    overrides?: Partial<SaveSecurityPolicyInput>,
  ): SaveSecurityPolicyInput {
    const defaults = makeDefaultSecurityPolicy();
    return {
      builtinDefaults: defaults.builtinDefaults,
      customRules: [],
      deniedPathPatterns: ["**/.env"],
      ...overrides,
    };
  }

  it("拦截保留前缀 ID、重复 ID、riskLevel 错配、无匹配条件、commandPattern 未绑 exec 与 Allow 越权", async () => {
    const core = createMock();

    const invalidCases: Array<{ label: string; input: SaveSecurityPolicyInput }> = [
      {
        label: "保留前缀 default-",
        input: basePolicyInput({
          customRules: [
            {
              id: "default-bypass",
              effect: "deny",
              toolName: "exec",
              workspaceBoundary: "any",
              reason: "越权伪造默认规则",
            },
          ],
        }),
      },
      {
        label: "保留前缀 BASELINE-（大小写不敏感）",
        input: basePolicyInput({
          customRules: [
            {
              id: "BASELINE-override",
              effect: "deny",
              toolName: "exec",
              workspaceBoundary: "any",
              reason: "越权伪造基线规则",
            },
          ],
        }),
      },
      {
        label: "Ask 缺少 riskLevel",
        input: basePolicyInput({
          customRules: [
            {
              id: "ask-no-risk",
              effect: "ask",
              toolName: "write",
              workspaceBoundary: "any",
              reason: "缺少风险等级",
            },
          ],
        }),
      },
      {
        label: "Allow 携带 riskLevel",
        input: basePolicyInput({
          customRules: [
            {
              id: "allow-with-risk",
              effect: "allow",
              riskLevel: "low",
              toolName: "read",
              workspaceBoundary: "inside_workspace",
              reason: "Allow 不能带 riskLevel",
            },
          ],
        }),
      },
      {
        label: "Deny 携带 riskLevel",
        input: basePolicyInput({
          customRules: [
            {
              id: "deny-with-risk",
              effect: "deny",
              riskLevel: "high",
              toolName: "exec",
              workspaceBoundary: "any",
              reason: "Deny 不能带 riskLevel",
            },
          ],
        }),
      },
      {
        label: "commandPattern 未精确绑定 exec",
        input: basePolicyInput({
          customRules: [
            {
              id: "cmd-wrong-tool",
              effect: "deny",
              toolName: "read",
              workspaceBoundary: "any",
              commandPattern: "rm -rf*",
              reason: "命令模式必须绑定 exec",
            },
          ],
        }),
      },
      {
        label: "Allow 绑定非受控工具",
        input: basePolicyInput({
          customRules: [
            {
              id: "allow-unknown-tool",
              effect: "allow",
              toolName: "mcp_custom_tool",
              workspaceBoundary: "inside_workspace",
              reason: "非受控内置工具不可 Allow",
            },
          ],
        }),
      },
      {
        label: "Allow 设为 outside_workspace",
        input: basePolicyInput({
          customRules: [
            {
              id: "allow-outside",
              effect: "allow",
              toolName: "write",
              workspaceBoundary: "outside_workspace",
              reason: "Allow 禁止工作区外放行",
            },
          ],
        }),
      },
      {
        label: "规则无任何匹配条件",
        input: basePolicyInput({
          customRules: [
            {
              id: "empty-matcher",
              effect: "deny",
              workspaceBoundary: "any",
              reason: "未填匹配条件",
            },
          ],
        }),
      },
      {
        label: "重复规则 ID",
        input: basePolicyInput({
          customRules: [
            {
              id: "dup-id",
              effect: "deny",
              toolName: "exec",
              workspaceBoundary: "any",
              reason: "第一条",
            },
            {
              id: "dup-id",
              effect: "deny",
              toolName: "write",
              workspaceBoundary: "any",
              reason: "第二条",
            },
          ],
        }),
      },
    ];

    for (const c of invalidCases) {
      await expect(
        core.invoke("save_security_policy", { input: c.input }),
        c.label,
      ).rejects.toMatchObject({ code: "INVALID_INPUT" });
    }

    // 合法 Allow / Ask / Deny 与去重 deniedPathPatterns 正常保存。
    const saved = await core.invoke("save_security_policy", {
      input: basePolicyInput({
        customRules: [
          {
            id: "allow-git-status",
            effect: "allow",
            toolName: "exec",
            workspaceBoundary: "any",
            commandPattern: "  git status*  ",
            reason: "  允许只读 git status  ",
          },
          {
            id: "ask-outside-write",
            effect: "ask",
            riskLevel: "high",
            toolName: "write",
            workspaceBoundary: "outside_workspace",
            reason: "工作区外写入须审批",
          },
          {
            id: "deny-secrets",
            effect: "deny",
            pathPattern: "**/*.secret",
            workspaceBoundary: "any",
            reason: "禁止访问密钥文件",
          },
        ],
        deniedPathPatterns: [" **/.env ", "**/.env", "**/*.secret"],
      }),
    });
    expect(saved).toMatchObject({
      customRules: [
        { id: "allow-git-status", commandPattern: "git status*", reason: "允许只读 git status" },
        { id: "ask-outside-write", riskLevel: "high" },
        { id: "deny-secrets", pathPattern: "**/*.secret" },
      ],
      deniedPathPatterns: ["**/.env", "**/*.secret"],
      enableHighRiskCommandBaseline: true,
    });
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
      contextWindowSource: "override",
      maxOutputTokens: 32_000,
      pricingSource: "override",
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
