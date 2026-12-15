import { render, screen } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { afterEach, describe, expect, it, vi } from "vitest";

import type {
  PromptAssetsSnapshotDto,
  PromptSettingsDto,
  UpdatePromptSettingsInput,
} from "@/types/ipc-prompts";

import { PresetsAndProfileView } from "./PresetsAndProfileView";
import { usePromptAssets } from "./use-prompt-assets";

const getSnapshotMock = vi.fn<(input?: { workspaceRoot?: string | null }) => Promise<PromptAssetsSnapshotDto>>();
const updateSettingsMock = vi.fn<(input: UpdatePromptSettingsInput) => Promise<PromptSettingsDto>>();

vi.mock("@/services/prompts", () => ({
  getPromptAssetsSnapshot: (input?: { workspaceRoot?: string | null }) => getSnapshotMock(input),
  savePromptAsset: vi.fn(),
  deletePromptAsset: vi.fn(),
  importSkillDirectory: vi.fn(),
  updatePromptSettings: (input: UpdatePromptSettingsInput) => updateSettingsMock(input),
  openPromptAssetsDir: vi.fn(async () => {}),
}));

function makeSnapshot(overrides: Partial<PromptAssetsSnapshotDto> = {}): PromptAssetsSnapshotDto {
  return {
    workspaceTrusted: true,
    settings: {
      defaultPresetId: "code-assistant",
      externalInstructionsEnabled: true,
      extendedPromptCacheTtl: false,
    },
    presets: [
      {
        id: "code-assistant",
        name: "代码助手",
        description: "内置全能代码协作助手",
        scope: "builtin",
        readonly: true,
        enabled: true,
        body: "Builtin assistant prompt",
      },
    ],
    rules: [],
    skills: [],
    templates: [],
    diagnostics: [],
    ...overrides,
  };
}

function PresetsHarness() {
  const controller = usePromptAssets({ enabled: true, workspaceRoot: "/repo/alpha" });
  return <PresetsAndProfileView controller={controller} />;
}

describe("PresetsAndProfileView 延长缓存保留全局开关", () => {
  afterEach(() => {
    vi.clearAllMocks();
  });

  it("展示缓存策略说明，并支持开关乐观持久化、失败回滚与悬空预设归一", async () => {
    const user = userEvent.setup({ delay: null });
    getSnapshotMock.mockResolvedValueOnce(makeSnapshot());
    render(<PresetsHarness />);

    const cacheTtlSwitch = await screen.findByRole("switch", { name: "延长缓存保留" });
    expect(cacheTtlSwitch).toHaveAttribute("aria-checked", "false");
    expect(
      screen.getByText(/仅影响 Anthropic 1h（写价 2x）与 OpenAI 新代付费 12h；OpenAI 免费 24h 模型默认自动开启/),
    ).toBeVisible();

    updateSettingsMock.mockRejectedValueOnce({
      code: "STORAGE_ERROR",
      message: "缓存策略写盘失败",
      retryable: false,
    });
    await user.click(cacheTtlSwitch);
    expect(await screen.findByRole("alert")).toHaveTextContent("缓存策略写盘失败");
    expect(cacheTtlSwitch).toHaveAttribute("aria-checked", "false");

    updateSettingsMock.mockResolvedValueOnce({
      defaultPresetId: "code-assistant",
      externalInstructionsEnabled: true,
      extendedPromptCacheTtl: true,
    });
    await user.click(cacheTtlSwitch);
    expect(updateSettingsMock).toHaveBeenLastCalledWith({
      defaultPresetId: "code-assistant",
      externalInstructionsEnabled: true,
      extendedPromptCacheTtl: true,
    });
    expect(cacheTtlSwitch).toHaveAttribute("aria-checked", "true");
  });

  it("悬空默认预设下切换延长缓存保留时将 defaultPresetId 归一化为 null", async () => {
    const user = userEvent.setup({ delay: null });
    getSnapshotMock.mockResolvedValueOnce(
      makeSnapshot({
        settings: {
          defaultPresetId: "missing-preset",
          externalInstructionsEnabled: true,
          extendedPromptCacheTtl: false,
        },
      }),
    );
    updateSettingsMock.mockResolvedValueOnce({
      externalInstructionsEnabled: true,
      extendedPromptCacheTtl: true,
    });

    render(<PresetsHarness />);
    const cacheTtlSwitch = await screen.findByRole("switch", { name: "延长缓存保留" });
    await user.click(cacheTtlSwitch);

    expect(updateSettingsMock).toHaveBeenLastCalledWith({
      defaultPresetId: null,
      externalInstructionsEnabled: true,
      extendedPromptCacheTtl: true,
    });
    expect(cacheTtlSwitch).toHaveAttribute("aria-checked", "true");
  });
});
