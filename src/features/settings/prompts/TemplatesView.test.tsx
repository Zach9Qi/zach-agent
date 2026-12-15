import { render, screen, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { afterEach, describe, expect, it, vi } from "vitest";

import type {
  OpenPromptAssetsDirInput,
  PromptAssetDeleteInput,
  PromptAssetSaveInput,
  PromptAssetsSnapshotDto,
  PromptSettingsDto,
  UpdatePromptSettingsInput,
} from "@/types/ipc-prompts";

import { TemplatesView } from "./TemplatesView";
import { usePromptAssets } from "./use-prompt-assets";

const getSnapshotMock = vi.fn<(input?: { workspaceRoot?: string | null }) => Promise<PromptAssetsSnapshotDto>>();
const saveAssetMock = vi.fn<(input: PromptAssetSaveInput) => Promise<PromptAssetsSnapshotDto>>();
const deleteAssetMock = vi.fn<(input: PromptAssetDeleteInput) => Promise<PromptAssetsSnapshotDto>>();
const openDirMock = vi.fn<(input: OpenPromptAssetsDirInput) => Promise<void>>();

vi.mock("@/services/prompts", () => ({
  getPromptAssetsSnapshot: (input?: { workspaceRoot?: string | null }) => getSnapshotMock(input),
  savePromptAsset: (input: PromptAssetSaveInput) => saveAssetMock(input),
  deletePromptAsset: (input: PromptAssetDeleteInput) => deleteAssetMock(input),
  importSkillDirectory: vi.fn(),
  pickSkillDirectory: vi.fn(async () => null),
  watchSkillDirectoryDrops: vi.fn(async () => {}),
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
    skills: [],
    templates: [
      {
        id: "review",
        title: "代码审查",
        description: "检查改动正确性与边界条件",
        scope: "global",
        readonly: false,
        sourcePath: "templates/review.md",
        args: [{ name: "scope", label: "审查范围", defaultValue: "src/", required: true }],
        body: "请围绕 {{scope}} 审查：{{input}}",
      },
      {
        id: "release-check",
        title: "发布检查单",
        description: "仓库内标准核对模板",
        scope: "workspace",
        readonly: true,
        sourcePath: ".agents/templates/release-check.md",
        args: [{ name: "version", required: true }],
        body: "Verify release {{version}}: {{input}}",
      },
    ],
    diagnostics: [
      {
        code: "template_id_conflict",
        severity: "warning",
        message: "快捷模板 `.agents/templates/compact.md` 使用了保留系统斜杠命令名 `compact`，已忽略",
        sourcePath: ".agents/templates/compact.md",
      },
    ],
    ...overrides,
  };
}

function TemplatesHarness() {
  const controller = usePromptAssets({ enabled: true, workspaceRoot: "/repo/alpha" });
  return <TemplatesView controller={controller} />;
}

async function pasteInto(user: ReturnType<typeof userEvent.setup>, element: Element, value: string) {
  await user.click(element);
  if (value) await user.paste(value);
}

describe("TemplatesView 快捷模板 CRUD、单遍展开预览与只读隔离", () => {
  afterEach(() => {
    vi.clearAllMocks();
  });

  it("支持新建模板表单校验（底栏报错）、参数配置、单遍即时预览、编辑、删除与工作区只读查看", async () => {
    const user = userEvent.setup({ delay: null });
    const initialSnap = makeSnapshot();
    getSnapshotMock.mockResolvedValue(initialSnap);
    openDirMock.mockResolvedValueOnce();

    render(<TemplatesHarness />);

    // 1. 列表展示全局与工作区只读模板，工作区模板不提供删除按钮
    const globalList = await screen.findByRole("list", { name: "全局快捷模板列表" });
    expect(within(globalList).getByText("代码审查")).toBeVisible();
    expect(within(globalList).getByText("/review")).toBeVisible();
    expect(within(globalList).getByText("参数：scope*")).toBeVisible();

    const wsList = screen.getByRole("list", { name: "工作区快捷模板列表" });
    expect(within(wsList).getByText("发布检查单")).toBeVisible();
    expect(within(wsList).getByText("工作区只读")).toBeVisible();
    expect(within(wsList).queryByRole("button", { name: /删除快捷模板/ })).toBeNull();
    expect(
      screen.getByText(/保留系统斜杠命令名 `compact`，已忽略/),
    ).toBeVisible();

    await user.click(screen.getByRole("button", { name: "打开目录" }));
    expect(openDirMock).toHaveBeenCalledWith({ kind: "templates" });

    // 2. 新建模板：底栏校验必填标题/正文与非法/保留 ID，单遍即时预览生效
    await user.click(screen.getByRole("button", { name: "新建模板" }));
    const createDialog = screen.getByRole("dialog", { name: "新建快捷模板" });

    // 空标题报错
    await user.click(within(createDialog).getByRole("button", { name: "创建模板" }));
    expect(within(createDialog).getByRole("alert")).toHaveTextContent("请输入模板标题");

    await pasteInto(user, within(createDialog).getByLabelText("模板标题"), "安全审计");
    const idField = within(createDialog).getByLabelText("模板 ID");
    await user.clear(idField);
    await pasteInto(user, idField, "compact");
    await user.click(within(createDialog).getByRole("button", { name: "创建模板" }));
    expect(within(createDialog).getByRole("alert")).toHaveTextContent(
      "模板 ID「compact」与系统保留斜杠命令冲突",
    );

    await user.clear(idField);
    await pasteInto(user, idField, "sec-audit");
    await user.click(within(createDialog).getByRole("button", { name: "创建模板" }));
    expect(within(createDialog).getByRole("alert")).toHaveTextContent("请输入模板正文内容");

    // 添加具名参数并校验单遍即时预览不二次展开 {{input}} 内的 {{target}}
    await user.click(within(createDialog).getByRole("button", { name: "添加参数" }));
    await pasteInto(user, within(createDialog).getByLabelText("变量名（1）"), "target");
    await pasteInto(user, within(createDialog).getByLabelText("默认值"), "crates/prompt-kit");
    await pasteInto(
      user,
      within(createDialog).getByLabelText("模板正文（Markdown）"),
      "审计 {{target}}：{{input}}",
    );
    const sampleInput = within(createDialog).getByLabelText("示例 {{input}}");
    await user.clear(sampleInput);
    await pasteInto(user, sampleInput, "检查 {{target}} 软链");
    expect(within(createDialog).getByLabelText("模板展开预览结果")).toHaveTextContent(
      "审计 crates/prompt-kit：检查 {{target}} 软链",
    );

    saveAssetMock.mockResolvedValueOnce(
      makeSnapshot({
        templates: [
          ...initialSnap.templates,
          {
            id: "sec-audit",
            title: "安全审计",
            description: "",
            scope: "global",
            readonly: false,
            sourcePath: "templates/sec-audit.md",
            args: [{ name: "target", defaultValue: "crates/prompt-kit", required: false }],
            body: "审计 {{target}}：{{input}}",
          },
        ],
      }),
    );
    await user.click(within(createDialog).getByRole("button", { name: "创建模板" }));
    expect(saveAssetMock).toHaveBeenCalledWith({
      kind: "template",
      id: "sec-audit",
      title: "安全审计",
      description: "",
      args: [{ name: "target", defaultValue: "crates/prompt-kit", required: false }],
      body: "审计 {{target}}：{{input}}",
    });
    expect(await within(globalList).findByText("安全审计")).toBeVisible();

    // 3. 工作区只读模板仅提供查看（只读正文 + 关闭按钮）
    await user.click(within(wsList).getByRole("button", { name: "查看" }));
    const readonlyDialog = screen.getByRole("dialog", { name: "查看工作区快捷模板「发布检查单」" });
    expect(within(readonlyDialog).getByLabelText("模板正文（Markdown）")).toHaveAttribute("readonly");
    await user.click(within(readonlyDialog).getByRole("button", { name: "关闭" }));

    // 4. 删除全局快捷模板默焦「取消」，确认后调 deletePromptAsset({ kind: "template" })
    deleteAssetMock.mockResolvedValueOnce(initialSnap);
    await user.click(screen.getByRole("button", { name: "删除快捷模板 安全审计" }));
    const deleteDialog = screen.getByRole("dialog", { name: "删除快捷模板「安全审计」？" });
    expect(within(deleteDialog).getByRole("button", { name: "取消" })).toHaveFocus();
    await user.click(within(deleteDialog).getByRole("button", { name: "确认删除" }));
    expect(deleteAssetMock).toHaveBeenCalledWith({
      kind: "template",
      id: "sec-audit",
      scope: "global",
    });
  });
});
