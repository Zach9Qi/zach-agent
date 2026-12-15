import { act, render, screen, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { afterEach, describe, expect, it, vi } from "vitest";

import type { SkillDirectoryDropEvent } from "@/services/prompts";
import type {
  ImportSkillDirectoryInput,
  ImportSkillDirectoryResultDto,
  OpenPromptAssetsDirInput,
  PromptAssetDeleteInput,
  PromptAssetSaveInput,
  PromptAssetsSnapshotDto,
  PromptSettingsDto,
  UpdatePromptSettingsInput,
} from "@/types/ipc-prompts";

import { SkillsView } from "./SkillsView";
import { usePromptAssets } from "./use-prompt-assets";

const getSnapshotMock = vi.fn<(input?: { workspaceRoot?: string | null }) => Promise<PromptAssetsSnapshotDto>>();
const importSkillMock = vi.fn<(input: ImportSkillDirectoryInput) => Promise<ImportSkillDirectoryResultDto>>();
const deleteAssetMock = vi.fn<(input: PromptAssetDeleteInput) => Promise<PromptAssetsSnapshotDto>>();
const pickSkillDirMock = vi.fn<() => Promise<string | null>>();
const openDirMock = vi.fn<(input: OpenPromptAssetsDirInput) => Promise<void>>();
let dropCallback: ((event: SkillDirectoryDropEvent) => void) | null = null;
const watchDropsMock = vi.fn(
  async (opts: { onEvent: (event: SkillDirectoryDropEvent) => void; signal?: AbortSignal }) => {
    dropCallback = opts.onEvent;
    opts.signal?.addEventListener(
      "abort",
      () => {
        if (dropCallback === opts.onEvent) {
          dropCallback = null;
        }
      },
      { once: true },
    );
  },
);

vi.mock("@/services/prompts", () => ({
  getPromptAssetsSnapshot: (input?: { workspaceRoot?: string | null }) => getSnapshotMock(input),
  savePromptAsset: (input: PromptAssetSaveInput) => vi.fn().mockResolvedValue(input)(),
  deletePromptAsset: (input: PromptAssetDeleteInput) => deleteAssetMock(input),
  importSkillDirectory: (input: ImportSkillDirectoryInput) => importSkillMock(input),
  pickSkillDirectory: () => pickSkillDirMock(),
  watchSkillDirectoryDrops: (opts: {
    onEvent: (event: SkillDirectoryDropEvent) => void;
    signal?: AbortSignal;
  }) => watchDropsMock(opts),
  updatePromptSettings: (input: UpdatePromptSettingsInput) =>
    vi.fn<() => Promise<PromptSettingsDto>>().mockResolvedValue({
      externalInstructionsEnabled: input.externalInstructionsEnabled,
      extendedPromptCacheTtl: input.extendedPromptCacheTtl,
    })(),
  openPromptAssetsDir: (input: OpenPromptAssetsDirInput) => openDirMock(input),
}));

function makeSnapshot(overrides: Partial<PromptAssetsSnapshotDto> = {}): PromptAssetsSnapshotDto {
  return {
    workspaceRoot: "/repo/alpha",
    workspaceTrusted: true,
    settings: { externalInstructionsEnabled: true, extendedPromptCacheTtl: false },
    presets: [],
    rules: [],
    skills: [
      {
        id: "release-notes",
        name: "release-notes",
        displayName: "发布说明整理",
        description: "整理变更日志与门禁清单",
        scope: "global",
        readonly: false,
        sourcePath: "skills/release-notes/SKILL.md",
        domains: ["docs"],
        invocation: "auto",
        requiredTools: [],
        missingTools: [],
        contextMode: "inline",
      },
      {
        id: "repo-audit",
        name: "repo-audit",
        displayName: "仓库安全审计",
        description: "检查敏感路径与依赖漏洞",
        scope: "workspace",
        readonly: true,
        sourcePath: ".agents/skills/repo-audit/SKILL.md",
        domains: ["security"],
        invocation: "manual_only",
        requiredTools: ["terminal_exec"],
        missingTools: ["terminal_exec"],
        contextMode: "inline",
      },
    ],
    templates: [],
    diagnostics: [
      {
        code: "skill_missing_tools",
        severity: "warning",
        message: "技能 repo-audit 缺少所需工具 terminal_exec，已从模型目录隐藏",
        sourcePath: ".agents/skills/repo-audit/SKILL.md",
      },
    ],
    ...overrides,
  };
}

function SkillsHarness({ active = true }: { active?: boolean }) {
  const controller = usePromptAssets({ enabled: true, workspaceRoot: "/repo/alpha" });
  return <SkillsView controller={controller} active={active} />;
}

describe("SkillsView 技能列表、文件夹导入、拖放冲突与删除确认", () => {
  afterEach(() => {
    vi.clearAllMocks();
    dropCallback = null;
  });

  it("区分全局与工作区只读技能、展示自动/仅手动与缺失工具诊断，且支持打开目录与删除全局技能", async () => {
    const user = userEvent.setup({ delay: null });
    const initialSnap = makeSnapshot();
    getSnapshotMock.mockResolvedValue(initialSnap);
    openDirMock.mockResolvedValueOnce();

    render(<SkillsHarness />);

    const globalList = await screen.findByRole("list", { name: "全局技能列表" });
    expect(within(globalList).getByText("发布说明整理")).toBeVisible();
    expect(within(globalList).getByText("全局")).toBeVisible();
    expect(within(globalList).getByText("自动")).toBeVisible();

    const wsList = screen.getByRole("list", { name: "工作区技能列表" });
    expect(within(wsList).getByText("仓库安全审计")).toBeVisible();
    expect(within(wsList).getByText("工作区只读")).toBeVisible();
    expect(within(wsList).getByText("仅手动")).toBeVisible();
    expect(within(wsList).getByText(/缺少所需工具依赖（terminal_exec）/)).toBeVisible();
    expect(within(wsList).queryByRole("button", { name: /删除技能/ })).toBeNull();
    expect(
      screen.getByText("技能 repo-audit 缺少所需工具 terminal_exec，已从模型目录隐藏"),
    ).toBeVisible();

    await user.click(screen.getByRole("button", { name: "打开目录" }));
    expect(openDirMock).toHaveBeenCalledWith({ kind: "skills" });

    // 删除全局技能弹窗默焦「取消」，确认后调用 deletePromptAsset({ kind: "skill" })
    deleteAssetMock.mockResolvedValueOnce(
      makeSnapshot({
        skills: initialSnap.skills.filter((s) => s.id !== "release-notes"),
      }),
    );
    await user.click(screen.getByRole("button", { name: "删除技能 发布说明整理" }));
    const deleteDialog = screen.getByRole("dialog", { name: "删除技能「发布说明整理」？" });
    expect(within(deleteDialog).getByRole("button", { name: "取消" })).toHaveFocus();
    await user.click(within(deleteDialog).getByRole("button", { name: "确认删除" }));
    expect(deleteAssetMock).toHaveBeenCalledWith({
      kind: "skill",
      id: "release-notes",
      scope: "global",
    });
  });

  it("支持「导入技能」错误内联呈现及拖放重名冲突默焦取消确认覆盖", async () => {
    const user = userEvent.setup({ delay: null });
    const initialSnap = makeSnapshot();
    const updatedSnap = makeSnapshot({
      skills: [
        ...initialSnap.skills.filter((s) => s.id !== "release-notes"),
        {
          id: "release-notes",
          name: "release-notes",
          displayName: "发布说明 v2",
          description: "新版发布流程",
          scope: "global",
          readonly: false,
          sourcePath: "skills/release-notes/SKILL.md",
          domains: [],
          invocation: "auto",
          requiredTools: [],
          missingTools: [],
          contextMode: "inline",
        },
      ],
    });
    getSnapshotMock.mockResolvedValueOnce(initialSnap).mockResolvedValueOnce(updatedSnap);

    render(<SkillsHarness active />);
    await screen.findByRole("list", { name: "全局技能列表" });

    // 1. 选目录导入遇到非法目录/符号链接：直接内联 role="alert" 报后端原因
    pickSkillDirMock.mockResolvedValueOnce("/tmp/invalid-skill");
    importSkillMock.mockRejectedValueOnce({
      code: "INVALID_INPUT",
      message: "源技能目录根目录缺少 `SKILL.md`",
      retryable: false,
    });
    await user.click(screen.getByRole("button", { name: "导入技能" }));
    expect(importSkillMock).toHaveBeenCalledWith({
      sourceDir: "/tmp/invalid-skill",
      overwrite: false,
    });
    expect(await screen.findByRole("alert")).toHaveTextContent(
      "源技能目录根目录缺少 `SKILL.md`",
    );

    // 2. 多目录同时拖入：触发内联报错并不调后端
    await act(async () => {
      dropCallback?.({ kind: "drop", paths: ["/tmp/a", "/tmp/b"] });
    });
    expect(screen.getByRole("alert")).toHaveTextContent("每次仅支持拖入 1 个技能目录");

    // 3. 拖入重名目录：先以 overwrite: false 调用，返回 CONFLICT 后弹出确认 Dialog（默焦「取消」）
    const replacedSkill = updatedSnap.skills[1];
    if (!replacedSkill) throw new Error("missing replaced skill fixture");
    importSkillMock
      .mockRejectedValueOnce({
        code: "CONFLICT",
        message: "技能 `release-notes` 已存在，如需替换请开启 overwrite",
        retryable: false,
      })
      .mockResolvedValueOnce({
        skill: replacedSkill,
        fileCount: 4,
        totalBytes: 2048,
        replacedExisting: true,
      });

    await act(async () => {
      dropCallback?.({ kind: "enter" });
    });
    expect(screen.getByText("松开鼠标以导入该技能目录")).toBeVisible();

    await act(async () => {
      dropCallback?.({ kind: "drop", paths: ["/tmp/release-notes"] });
    });
    const conflictDialog = await screen.findByRole("dialog", { name: "覆盖已有技能？" });
    expect(within(conflictDialog).getByRole("button", { name: "取消" })).toHaveFocus();
    expect(within(conflictDialog).getByText("/tmp/release-notes")).toBeVisible();

    // 确认覆盖后以 overwrite: true 提交并显示导入成功提示
    await user.click(within(conflictDialog).getByRole("button", { name: "确认覆盖" }));
    expect(importSkillMock).toHaveBeenLastCalledWith({
      sourceDir: "/tmp/release-notes",
      overwrite: true,
    });
    expect(await screen.findByText(/已覆盖更新技能「发布说明 v2」（4 个文件）/)).toBeVisible();
  });

  it("非激活态（active=false）不订阅窗口拖放事件，防止切走设置页后误拦截聊天区文件拖放", async () => {
    getSnapshotMock.mockResolvedValue(makeSnapshot());
    const { rerender } = render(<SkillsHarness active={false} />);
    await screen.findByRole("list", { name: "全局技能列表" });
    expect(watchDropsMock).not.toHaveBeenCalled();

    rerender(<SkillsHarness active />);
    expect(watchDropsMock).toHaveBeenCalledTimes(1);
    expect(dropCallback).not.toBeNull();

    rerender(<SkillsHarness active={false} />);
    expect(dropCallback).toBeNull();
  });
});
