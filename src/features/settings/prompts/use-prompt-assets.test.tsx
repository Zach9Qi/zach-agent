import { act, renderHook } from "@testing-library/react";
import { afterEach, describe, expect, it, vi } from "vitest";

import type {
  ImportSkillDirectoryInput,
  ImportSkillDirectoryResultDto,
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
const importSkillMock = vi.fn<(input: ImportSkillDirectoryInput) => Promise<ImportSkillDirectoryResultDto>>();
const updateSettingsMock = vi.fn<(input: UpdatePromptSettingsInput) => Promise<PromptSettingsDto>>();

vi.mock("@/services/prompts", () => ({
  getPromptAssetsSnapshot: (input?: { workspaceRoot?: string | null }) => getSnapshotMock(input),
  savePromptAsset: (input: PromptAssetSaveInput) => saveAssetMock(input),
  deletePromptAsset: (input: PromptAssetDeleteInput) => deleteAssetMock(input),
  importSkillDirectory: (input: ImportSkillDirectoryInput) => importSkillMock(input),
  updatePromptSettings: (input: UpdatePromptSettingsInput) => updateSettingsMock(input),
  openPromptAssetsDir: vi.fn(async () => {}),
}));

function makeSnapshot(overrides: Partial<PromptAssetsSnapshotDto> = {}): PromptAssetsSnapshotDto {
  return {
    workspaceTrusted: true,
    settings: { defaultPresetId: "code-assistant", externalInstructionsEnabled: true, extendedPromptCacheTtl: false },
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
        extendedPromptCacheTtl: true,
      });
    });
    expect(result.current.snapshot?.settings.externalInstructionsEnabled).toBe(false);
    expect(result.current.snapshot?.settings.extendedPromptCacheTtl).toBe(true);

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
    expect(result.current.snapshot?.settings.extendedPromptCacheTtl).toBe(false);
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
    const { presetDiagnostics, ruleDiagnostics, skillDiagnostics, templateDiagnostics } =
      partitionDiagnostics([
        { code: "frontmatter_parse_error", severity: "error", message: "profile bad", sourcePath: "profile.md" },
        { code: "rule_budget_truncated", severity: "warning", message: "rule truncated", sourcePath: "rules/a.md" },
        { code: "rule_budget_truncated", severity: "warning", message: "ws rule truncated", sourcePath: ".agents/rules/r1.md" },
        { code: "frontmatter_parse_error", severity: "error", message: "skill bad", sourcePath: "skills/s1/SKILL.md" },
        { code: "skill_missing_tools", severity: "warning", message: "missing tool", sourcePath: ".agents/skills/s2/SKILL.md" },
        { code: "frontmatter_parse_error", severity: "error", message: "tpl bad", sourcePath: "templates/t1.md" },
        { code: "frontmatter_parse_error", severity: "error", message: "ws tpl bad", sourcePath: ".agents/templates/t2.md" },
      ]);
    expect(presetDiagnostics.map((d) => d.sourcePath)).toEqual(["profile.md"]);
    expect(ruleDiagnostics.map((d) => d.sourcePath)).toEqual(["rules/a.md", ".agents/rules/r1.md"]);
    expect(skillDiagnostics.map((d) => d.sourcePath)).toEqual([
      "skills/s1/SKILL.md",
      ".agents/skills/s2/SKILL.md",
    ]);
    expect(templateDiagnostics.map((d) => d.sourcePath)).toEqual([
      "templates/t1.md",
      ".agents/templates/t2.md",
    ]);
  });

  it("importSkill 区分 CONFLICT 与一般错误，并在成功导入后刷新快照；模板乐观写入与回滚正常", async () => {
    const baseSnap = makeSnapshot({ workspaceRoot: "/repo/a" });
    const importedSkill = {
      id: "doc-sync",
      name: "doc-sync",
      displayName: "文档同步",
      description: "同步文档与索引",
      scope: "global" as const,
      readonly: false,
      sourcePath: "skills/doc-sync/SKILL.md",
      domains: [],
      invocation: "auto" as const,
      requiredTools: [],
      missingTools: [],
      contextMode: "inline" as const,
    };
    const afterImportSnap = makeSnapshot({ workspaceRoot: "/repo/a", skills: [importedSkill] });
    const onPresetsMutated = vi.fn();

    getSnapshotMock.mockResolvedValueOnce(baseSnap).mockResolvedValueOnce(afterImportSnap);
    importSkillMock
      .mockRejectedValueOnce({ code: "CONFLICT", message: "技能 doc-sync 已存在", retryable: false })
      .mockResolvedValueOnce({
        skill: importedSkill,
        fileCount: 3,
        totalBytes: 1024,
        replacedExisting: true,
      })
      .mockRejectedValueOnce({ code: "INVALID_INPUT", message: "缺少 SKILL.md", retryable: false });
    saveAssetMock.mockRejectedValueOnce({ code: "STORAGE_ERROR", message: "模板写盘失败", retryable: false });

    const { result } = renderHook(() =>
      usePromptAssets({ enabled: true, workspaceRoot: "/repo/a", onPresetsMutated }),
    );
    await act(async () => {
      await Promise.resolve();
    });

    // 1. CONFLICT (overwrite=false) 返回 conflict=true 且不污染 errors.skill
    let conflictRes!: Awaited<ReturnType<typeof result.current.importSkill>>;
    await act(async () => {
      conflictRes = await result.current.importSkill({ sourceDir: "/tmp/doc-sync", overwrite: false });
    });
    expect(conflictRes.ok).toBe(false);
    if (!conflictRes.ok) {
      expect(conflictRes.conflict).toBe(true);
    }
    expect(result.current.errors.skill).toBeNull();

    // 2. overwrite=true 成功后刷新快照并通知预设/资产监听方
    let okRes!: Awaited<ReturnType<typeof result.current.importSkill>>;
    await act(async () => {
      okRes = await result.current.importSkill({ sourceDir: "/tmp/doc-sync", overwrite: true });
    });
    expect(okRes.ok).toBe(true);
    expect(result.current.snapshot?.skills.map((s) => s.id)).toEqual(["doc-sync"]);
    expect(onPresetsMutated).toHaveBeenCalled();

    // 3. 一般错误写入 errors.skill
    let errRes!: Awaited<ReturnType<typeof result.current.importSkill>>;
    await act(async () => {
      errRes = await result.current.importSkill({ sourceDir: "/tmp/bad", overwrite: false });
    });
    expect(errRes.ok).toBe(false);
    if (!errRes.ok) {
      expect(errRes.conflict).toBe(false);
    }
    expect(result.current.errors.skill?.message).toBe("缺少 SKILL.md");

    // 4. 模板保存失败触发乐观回滚并写入 errors.template
    let saveOk = true;
    await act(async () => {
      saveOk = await result.current.saveAsset({
        kind: "template",
        id: "tpl-fail",
        title: "失败模板",
        description: "",
        args: [],
        body: "Hello {{input}}",
      });
    });
    expect(saveOk).toBe(false);
    expect(result.current.snapshot?.templates).toEqual([]);
    expect(result.current.errors.template?.message).toBe("模板写盘失败");
  });

  it("前序乐观写入失败紧接 importSkill 失败时回滚队列尾部残留状态", async () => {
    const baseSnap = makeSnapshot({ workspaceRoot: "/repo/a" });
    const pendingSave = createDeferred<never>();
    getSnapshotMock.mockResolvedValueOnce(baseSnap);
    saveAssetMock.mockReturnValueOnce(pendingSave.promise);
    importSkillMock.mockRejectedValueOnce({ code: "CONFLICT", message: "同名冲突", retryable: false });

    const { result } = renderHook(() =>
      usePromptAssets({ enabled: true, workspaceRoot: "/repo/a" }),
    );
    await act(async () => {
      await Promise.resolve();
    });

    let savePromise!: Promise<boolean>;
    let importPromise!: Promise<Awaited<ReturnType<typeof result.current.importSkill>>>;
    act(() => {
      savePromise = result.current.saveAsset({
        kind: "template",
        id: "ghost-tpl",
        title: "幽灵模板",
        description: "",
        args: [],
        body: "ghost",
      });
      importPromise = result.current.importSkill({ sourceDir: "/tmp/dup", overwrite: false });
    });

    expect(result.current.snapshot?.templates.map((t) => t.id)).toEqual(["ghost-tpl"]);

    await act(async () => {
      pendingSave.reject({ code: "STORAGE_ERROR", message: "写入失败", retryable: false });
      await Promise.all([savePromise, importPromise]);
    });

    expect(result.current.snapshot?.templates).toEqual([]);
    expect(result.current.errors.template?.message).toBe("写入失败");
  });
});
