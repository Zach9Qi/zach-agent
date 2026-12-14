import { act, renderHook } from "@testing-library/react";
import { afterEach, describe, expect, it, vi } from "vitest";

import type {
  PromptAssetDeleteInput,
  PromptAssetSaveInput,
  PromptAssetsSnapshotDto,
  PromptSettingsDto,
  UpdatePromptSettingsInput,
} from "@/types/ipc-prompts";

import { partitionDiagnostics } from "./prompt-asset-draft";
import { usePromptAssets } from "./use-prompt-assets";

const getSnapshotMock = vi.fn<(input?: { workspaceRoot?: string | null }) => Promise<PromptAssetsSnapshotDto>>();
const saveAssetMock = vi.fn<(input: PromptAssetSaveInput) => Promise<PromptAssetsSnapshotDto>>();
const deleteAssetMock = vi.fn<(input: PromptAssetDeleteInput) => Promise<PromptAssetsSnapshotDto>>();
const updateSettingsMock = vi.fn<(input: UpdatePromptSettingsInput) => Promise<PromptSettingsDto>>();

vi.mock("@/services/prompts", () => ({
  getPromptAssetsSnapshot: (input?: { workspaceRoot?: string | null }) => getSnapshotMock(input),
  savePromptAsset: (input: PromptAssetSaveInput) => saveAssetMock(input),
  deletePromptAsset: (input: PromptAssetDeleteInput) => deleteAssetMock(input),
  updatePromptSettings: (input: UpdatePromptSettingsInput) => updateSettingsMock(input),
  openPromptAssetsDir: vi.fn(async () => {}),
}));

function makeSnapshot(overrides: Partial<PromptAssetsSnapshotDto> = {}): PromptAssetsSnapshotDto {
  return {
    workspaceTrusted: true,
    settings: { defaultPresetId: "code-assistant", externalInstructionsEnabled: true },
    presets: [
      {
        id: "code-assistant",
        name: "代码助手",
        description: "内置",
        scope: "builtin",
        readonly: true,
        enabled: true,
        body: "Builtin",
      },
    ],
    rules: [],
    skills: [],
    templates: [],
    diagnostics: [],
    ...overrides,
  };
}

function createDeferred<T>() {
  let resolve!: (value: T) => void;
  let reject!: (reason?: unknown) => void;
  const promise = new Promise<T>((res, rej) => {
    resolve = res;
    reject = rej;
  });
  return { promise, resolve, reject };
}

describe("usePromptAssets 读写队列与序号解耦并发测试", () => {
  afterEach(() => {
    vi.resetAllMocks();
  });

  it("并发只读拉取失败时不阻断在途写操作失败回滚", async () => {
    const baseSnap = makeSnapshot({ workspaceRoot: "/repo/a" });
    const reloadFail = createDeferred<PromptAssetsSnapshotDto>();
    const writeFail = createDeferred<PromptSettingsDto>();

    getSnapshotMock.mockResolvedValueOnce(baseSnap).mockReturnValueOnce(reloadFail.promise);
    updateSettingsMock.mockReturnValueOnce(writeFail.promise);

    const { result, rerender } = renderHook(
      ({ trustKey }: { trustKey: string }) =>
        usePromptAssets({ enabled: true, workspaceRoot: "/repo/a", workspaceTrustKey: trustKey }),
      { initialProps: { trustKey: "trusted" } },
    );

    await act(async () => {
      await Promise.resolve();
    });
    expect(result.current.snapshot?.settings.externalInstructionsEnabled).toBe(true);

    // 先触发切信任键的异步读，再入队写操作使两者在途并发。
    rerender({ trustKey: "untrusted" });
    let writePromise!: Promise<boolean>;
    act(() => {
      writePromise = result.current.updateSettings({
        defaultPresetId: "code-assistant",
        externalInstructionsEnabled: false,
      });
    });
    expect(result.current.snapshot?.settings.externalInstructionsEnabled).toBe(false);

    await act(async () => {
      reloadFail.reject({ code: "IO_ERROR", message: "快照读取失败", retryable: true });
      await Promise.resolve();
    });
    expect(result.current.loadError?.message).toBe("快照读取失败");

    await act(async () => {
      writeFail.reject({ code: "STORAGE_ERROR", message: "写盘失败", retryable: false });
      expect(await writePromise).toBe(false);
    });

    expect(result.current.snapshot?.settings.externalInstructionsEnabled).toBe(true);
    expect(result.current.errors.settings?.message).toBe("写盘失败");
  });

  it("写盘前出发的慢读晚于写完成返回时不会用旧盘覆盖新写入", async () => {
    const baseSnap = makeSnapshot({ workspaceRoot: "/repo/a" });
    const slowRead = createDeferred<PromptAssetsSnapshotDto>();
    const writeDone = createDeferred<PromptAssetsSnapshotDto>();
    const postWriteSnap = makeSnapshot({
      workspaceRoot: "/repo/a",
      presets: [
        ...baseSnap.presets,
        {
          id: "new-preset",
          name: "新写入预设",
          description: "desc",
          scope: "global",
          readonly: false,
          enabled: true,
          body: "Body",
        },
      ],
    });

    getSnapshotMock
      .mockResolvedValueOnce(baseSnap)
      .mockReturnValueOnce(slowRead.promise)
      .mockResolvedValueOnce(postWriteSnap);
    saveAssetMock.mockReturnValueOnce(writeDone.promise);

    const { result, rerender } = renderHook(
      ({ trustKey }: { trustKey: string }) =>
        usePromptAssets({ enabled: true, workspaceRoot: "/repo/a", workspaceTrustKey: trustKey }),
      { initialProps: { trustKey: "untrusted" } },
    );
    await act(async () => {
      await Promise.resolve();
    });

    // 先触发慢读（读到未写入前的旧盘），紧接着入队写操作并先完成写入。
    rerender({ trustKey: "trusted" });
    let savePromise!: Promise<boolean>;
    act(() => {
      savePromise = result.current.saveAsset({
        kind: "preset",
        id: "new-preset",
        name: "新写入预设",
        description: "desc",
        enabled: true,
        body: "Body",
      });
    });

    await act(async () => {
      writeDone.resolve(postWriteSnap);
      expect(await savePromise).toBe(true);
    });
    expect(result.current.snapshot?.presets.some((p) => p.id === "new-preset")).toBe(true);

    // 慢读返回旧快照（不含 new-preset），应被识别并排空后重拉而不回退已提交状态。
    await act(async () => {
      slowRead.resolve(baseSnap);
      await Promise.resolve();
      await Promise.resolve();
      await Promise.resolve();
    });
    expect(getSnapshotMock).toHaveBeenCalledTimes(3);
    expect(result.current.loading).toBe(false);
    expect(result.current.snapshot?.presets.some((p) => p.id === "new-preset")).toBe(true);
  });

  it("手动 refresh 与并发写入/自动加载重叠后 loading 正确收口为 false", async () => {
    const baseSnap = makeSnapshot();
    const manualRead = createDeferred<PromptAssetsSnapshotDto>();

    getSnapshotMock
      .mockResolvedValueOnce(baseSnap)
      .mockReturnValueOnce(manualRead.promise)
      .mockResolvedValueOnce(baseSnap);

    const { result, rerender } = renderHook(
      ({ trustKey }: { trustKey: string }) =>
        usePromptAssets({ enabled: true, workspaceRoot: "/repo/a", workspaceTrustKey: trustKey }),
      { initialProps: { trustKey: "trusted" } },
    );
    await act(async () => {
      await Promise.resolve();
    });

    let refreshPromise!: Promise<void>;
    act(() => {
      refreshPromise = result.current.refresh();
    });
    expect(result.current.loading).toBe(true);

    rerender({ trustKey: "untrusted" });
    await act(async () => {
      manualRead.resolve(baseSnap);
      await refreshPromise;
    });

    expect(result.current.loading).toBe(false);
  });

  it("partitionDiagnostics 正确分流 profile.md 与技能/模板诊断", () => {
    const { presetDiagnostics, ruleDiagnostics } = partitionDiagnostics([
      { code: "frontmatter_parse_error", severity: "error", message: "profile bad", sourcePath: "profile.md" },
      { code: "rule_budget_truncated", severity: "warning", message: "rule truncated", sourcePath: "rules/a.md" },
      { code: "frontmatter_parse_error", severity: "error", message: "skill bad", sourcePath: ".zach/skills/s1/SKILL.md" },
      { code: "frontmatter_parse_error", severity: "error", message: "tpl bad", sourcePath: "templates/t1.md" },
    ]);
    expect(presetDiagnostics.map((d) => d.sourcePath)).toEqual(["profile.md"]);
    expect(ruleDiagnostics.map((d) => d.sourcePath)).toEqual(["rules/a.md"]);
  });
});
