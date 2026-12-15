import { act, render, screen, within } from "@testing-library/react";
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

import { PromptAssetsSection } from "./PromptAssetsSection";
import { usePromptAssets } from "./use-prompt-assets";

const getSnapshotMock = vi.fn<(input?: { workspaceRoot?: string | null }) => Promise<PromptAssetsSnapshotDto>>();
const saveAssetMock = vi.fn<(input: PromptAssetSaveInput) => Promise<PromptAssetsSnapshotDto>>();
const deleteAssetMock = vi.fn<(input: PromptAssetDeleteInput) => Promise<PromptAssetsSnapshotDto>>();
const updateSettingsMock = vi.fn<(input: UpdatePromptSettingsInput) => Promise<PromptSettingsDto>>();
const openDirMock = vi.fn<(input: OpenPromptAssetsDirInput) => Promise<void>>();

vi.mock("@/services/prompts", () => ({
  getPromptAssetsSnapshot: (input?: { workspaceRoot?: string | null }) => getSnapshotMock(input),
  savePromptAsset: (input: PromptAssetSaveInput) => saveAssetMock(input),
  deletePromptAsset: (input: PromptAssetDeleteInput) => deleteAssetMock(input),
  importSkillDirectory: vi.fn(),
  pickSkillDirectory: vi.fn(async () => null),
  watchSkillDirectoryDrops: vi.fn(async () => {}),
  updatePromptSettings: (input: UpdatePromptSettingsInput) => updateSettingsMock(input),
  openPromptAssetsDir: (input: OpenPromptAssetsDirInput) => openDirMock(input),
}));

function makeSnapshot(overrides: Partial<PromptAssetsSnapshotDto> = {}): PromptAssetsSnapshotDto {
  return {
    workspaceTrusted: true,
    settings: { defaultPresetId: "code-assistant", externalInstructionsEnabled: true, extendedPromptCacheTtl: false },
    profile: { enabled: true, body: "Always keep TypeScript strict.", sourcePath: "profile.md" },
    presets: [
      { id: "code-assistant", name: "代码助手", description: "内置全能代码协作助手", scope: "builtin", readonly: true, enabled: true, body: "Builtin assistant prompt" },
      { id: "security-auditor", name: "安全审查员", description: "偏重权限与边界审计", scope: "global", readonly: false, enabled: true, body: "Audit trust boundaries carefully.", defaultReasoningEffort: "high", allowedTools: ["read"] },
    ],
    rules: [
      { id: "ts-strict", title: "TS 严格类型规范", description: "禁止隐式 any", enabled: true, scope: "global", readonly: false, sourcePath: "rules/ts-strict.md", paths: ["src/**/*.ts"], body: "Never use any." },
      { id: "workspace-agents", title: "AGENTS.md 仓库规范", description: "受信任项目协定", enabled: true, scope: "workspace", readonly: true, sourcePath: "AGENTS.md", paths: [], body: "Run hx gate before pushing." },
    ],
    skills: [],
    templates: [],
    diagnostics: [],
    ...overrides,
  };
}

function PromptAssetsHarness({
  workspaceRoot = "/repo/alpha",
  workspaceTrustKey = "trusted",
  onPresetsMutated,
}: {
  workspaceRoot?: string | null;
  workspaceTrustKey?: string;
  onPresetsMutated?: () => void;
}) {
  const controller = usePromptAssets({ enabled: true, workspaceRoot, workspaceTrustKey, onPresetsMutated });
  return <PromptAssetsSection controller={controller} isDesktop />;
}

async function pasteInto(user: ReturnType<typeof userEvent.setup>, element: Element, value: string) {
  await user.click(element);
  if (value) await user.paste(value);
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

describe("PromptAssetsSection 与 usePromptAssets 状态管理", () => {
  afterEach(() => {
    vi.clearAllMocks();
  });

  it("请求序号防竞态丢弃过期工作区快照，并支持预设与画像即存回滚、复制与删除默焦取消", async () => {
    const user = userEvent.setup({ delay: null });
    const onPresetsMutated = vi.fn();

    const staleSnap = createDeferred<PromptAssetsSnapshotDto>();
    const freshSnap = makeSnapshot({
      workspaceRoot: "/repo/beta",
      presets: [
        ...makeSnapshot().presets,
        {
          id: "beta-reviewer",
          name: "Beta 审查员",
          description: "仅最新工作区存在",
          scope: "global",
          readonly: false,
          enabled: true,
          body: "Fresh workspace preset",
        },
      ],
    });
    getSnapshotMock
      .mockReturnValueOnce(staleSnap.promise)
      .mockResolvedValueOnce(freshSnap);

    const { rerender } = render(
      <PromptAssetsHarness
        workspaceRoot="/repo/alpha"
        onPresetsMutated={onPresetsMutated}
      />,
    );
    rerender(
      <PromptAssetsHarness
        workspaceRoot="/repo/beta"
        onPresetsMutated={onPresetsMutated}
      />,
    );

    expect(await screen.findByText("Beta 审查员")).toBeVisible();

    await act(async () => {
      staleSnap.resolve(
        makeSnapshot({
          workspaceRoot: "/repo/alpha",
          presets: [
            {
              id: "stale-only",
              name: "过期预设",
              description: "不应覆盖当前状态",
              scope: "global",
              readonly: false,
              enabled: true,
              body: "Stale",
            },
          ],
        }),
      );
      await Promise.resolve();
    });
    expect(screen.queryByText("过期预设")).toBeNull();
    expect(screen.getByText("Beta 审查员")).toBeVisible();

    // 1. 内置只读预设仅提供复制，不提供编辑与删除；外置指令开关即存失败自动回滚。
    const presetList = screen.getByRole("list", { name: "角色预设列表" });
    const builtinRow = within(presetList).getByText("代码助手").closest("li");
    expect(builtinRow).not.toBeNull();
    if (!builtinRow) return;
    expect(within(builtinRow).getByText("内置只读")).toBeVisible();
    expect(within(builtinRow).getByRole("button", { name: "复制为自定义预设" })).toBeVisible();
    expect(within(builtinRow).queryByRole("button", { name: "编辑" })).toBeNull();
    expect(within(builtinRow).queryByRole("button", { name: /删除预设/ })).toBeNull();

    updateSettingsMock.mockRejectedValueOnce({
      code: "STORAGE_ERROR",
      message: "写入 settings.json 失败",
      retryable: false,
    });
    const externalSwitch = screen.getByRole("switch", { name: "加载外部项目指令" });
    expect(externalSwitch).toHaveAttribute("aria-checked", "true");
    await user.click(externalSwitch);
    expect(await screen.findByRole("alert")).toHaveTextContent("写入 settings.json 失败");
    expect(externalSwitch).toHaveAttribute("aria-checked", "true");

    // 2. 默认预设选择支持切换并通知会话刷新列表。
    updateSettingsMock.mockResolvedValueOnce({
      defaultPresetId: "security-auditor",
      externalInstructionsEnabled: true,
      extendedPromptCacheTtl: false,
    });
    await user.click(screen.getByRole("combobox", { name: "新建会话默认预设" }));
    await user.click(within(screen.getByRole("listbox")).getByRole("option", { name: "安全审查员" }));
    expect(updateSettingsMock).toHaveBeenLastCalledWith({
      defaultPresetId: "security-auditor",
      externalInstructionsEnabled: true,
      extendedPromptCacheTtl: false,
    });
    expect(onPresetsMutated).toHaveBeenCalled();

    // 3. 个人画像保存走 savePromptAsset({ kind: "profile" })。
    saveAssetMock.mockResolvedValueOnce({
      ...freshSnap,
      profile: { enabled: true, body: "Prefer Rust and strict Vitest.", sourcePath: "profile.md" },
    });
    await user.click(screen.getByRole("button", { name: "编辑画像" }));
    const profileDialog = screen.getByRole("dialog", { name: "编辑个人画像（profile.md）" });
    const profileBody = within(profileDialog).getByLabelText("画像正文（Markdown）");
    await user.clear(profileBody);
    await pasteInto(user, profileBody, "Prefer Rust and strict Vitest.");
    await user.click(within(profileDialog).getByRole("button", { name: "保存" }));
    expect(saveAssetMock).toHaveBeenCalledWith({
      kind: "profile",
      enabled: true,
      body: "Prefer Rust and strict Vitest.",
    });

    // 4. 复制内置预设为自定义预设。
    saveAssetMock.mockResolvedValueOnce({
      ...freshSnap,
      presets: [
        ...freshSnap.presets,
        {
          id: "code-assistant-copy",
          name: "代码助手（副本）",
          description: "内置全能代码协作助手",
          scope: "global",
          readonly: false,
          enabled: true,
          body: "Builtin assistant prompt",
        },
      ],
    });
    await user.click(within(builtinRow).getByRole("button", { name: "复制为自定义预设" }));
    const copyDialog = screen.getByRole("dialog", { name: /基于「代码助手」复制预设/ });
    await user.click(within(copyDialog).getByRole("button", { name: "创建预设" }));
    expect(await screen.findByText("代码助手（副本）")).toBeVisible();

    // 5. 删除自定义预设弹窗默焦「取消」，确认删除调用 deletePromptAsset。
    deleteAssetMock.mockResolvedValueOnce(freshSnap);
    await user.click(screen.getByRole("button", { name: "删除预设 安全审查员" }));
    const deleteDialog = screen.getByRole("dialog", { name: "删除预设「安全审查员」？" });
    expect(within(deleteDialog).getByRole("button", { name: "取消" })).toHaveFocus();
    await user.click(within(deleteDialog).getByRole("button", { name: "确认删除" }));
    expect(deleteAssetMock).toHaveBeenCalledWith({
      kind: "preset",
      id: "security-auditor",
      scope: "global",
    });
  });

  it("规则子视图支持开关即存与回滚、新建规则、只读工作区规则查看、截断诊断与打开目录", async () => {
    const user = userEvent.setup({ delay: null });
    const snap = makeSnapshot({
      workspaceRoot: "/repo/alpha",
      diagnostics: [
        {
          code: "rule_budget_truncated",
          severity: "warning",
          message: "规则文件已按单条 8 KiB 预算截断",
          sourcePath: "rules/ts-strict.md",
          originalBytes: 10240,
          keptBytes: 8192,
        },
      ],
    });
    getSnapshotMock.mockResolvedValue(snap);
    render(<PromptAssetsHarness workspaceRoot="/repo/alpha" />);

    await screen.findByRole("radiogroup", { name: "指令与技能视图" });
    await user.click(screen.getByRole("radio", { name: "规则" }));

    // 1. 打开目录与诊断横幅呈现。
    openDirMock.mockResolvedValueOnce();
    await user.click(screen.getByRole("button", { name: "打开目录" }));
    expect(openDirMock).toHaveBeenCalledWith({ kind: "rules" });
    expect(screen.getByText("规则文件已按单条 8 KiB 预算截断")).toBeVisible();
    expect(screen.getByText(/已保留 8192 \/ 10240 字节/)).toBeVisible();

    // 2. 全局规则开关即存失败自动恢复。
    saveAssetMock.mockRejectedValueOnce({
      code: "STORAGE_ERROR",
      message: "写回规则文件失败",
      retryable: false,
    });
    const ruleSwitch = screen.getByRole("switch", { name: "启用规则 TS 严格类型规范" });
    expect(ruleSwitch).toHaveAttribute("aria-checked", "true");
    await user.click(ruleSwitch);
    expect(await screen.findByRole("alert")).toHaveTextContent("写回规则文件失败");
    expect(ruleSwitch).toHaveAttribute("aria-checked", "true");

    // 3. 新建全局规则。
    saveAssetMock.mockResolvedValueOnce({
      ...snap,
      rules: [
        ...snap.rules,
        {
          id: "rust-lint",
          title: "Rust Clippy 约束",
          description: "禁 unwrap",
          enabled: true,
          scope: "global",
          readonly: false,
          sourcePath: "rules/rust-lint.md",
          paths: ["crates/**/*.rs"],
          body: "Forbid unwrap in runtime crates.",
        },
      ],
    });
    await user.click(screen.getByRole("button", { name: "新建规则" }));
    const createRuleDialog = screen.getByRole("dialog", { name: "新建全局规则" });
    await pasteInto(user, within(createRuleDialog).getByLabelText("规则标题"), "Rust Clippy 约束");
    const ruleIdInput = within(createRuleDialog).getByLabelText("规则 ID");
    await user.clear(ruleIdInput);
    await pasteInto(user, ruleIdInput, "rust-lint");
    await pasteInto(user, within(createRuleDialog).getByLabelText("路径匹配"), "crates/**/*.rs");
    await pasteInto(
      user,
      within(createRuleDialog).getByLabelText("规则正文（Markdown）"),
      "Forbid unwrap in runtime crates.",
    );
    await user.click(within(createRuleDialog).getByRole("button", { name: "创建规则" }));
    expect(saveAssetMock).toHaveBeenLastCalledWith({
      kind: "rule",
      id: "rust-lint",
      title: "Rust Clippy 约束",
      description: "",
      enabled: true,
      paths: ["crates/**/*.rs"],
      body: "Forbid unwrap in runtime crates.",
    });

    // 4. 工作区只读规则仅支持查看弹窗（无开关/编辑/删除）。
    const wsList = screen.getByRole("list", { name: "工作区规则列表" });
    const wsRow = within(wsList).getByText("AGENTS.md 仓库规范").closest("li");
    expect(wsRow).not.toBeNull();
    if (!wsRow) return;
    expect(within(wsRow).getByText("工作区只读")).toBeVisible();
    expect(within(wsRow).queryByRole("switch")).toBeNull();
    await user.click(within(wsRow).getByRole("button", { name: "查看" }));
    const viewDialog = screen.getByRole("dialog", { name: "查看工作区规则「AGENTS.md 仓库规范」" });
    expect(within(viewDialog).getByLabelText("规则正文（Markdown）")).toHaveAttribute("readonly");
    await user.click(within(viewDialog).getByRole("button", { name: "关闭" }));
  });

  it("支持默认预设失败回滚、悬空预设下切换外置指令、删除真实报错与取消清错及只读弹窗隔离", async () => {
    const user = userEvent.setup({ delay: null });
    const snap = makeSnapshot({
      settings: { defaultPresetId: "deleted-preset", externalInstructionsEnabled: true, extendedPromptCacheTtl: false },
      diagnostics: [
        {
          code: "frontmatter_parse_error",
          severity: "error",
          message: "profile.md Frontmatter 格式无效",
          sourcePath: "profile.md",
        },
      ],
    });
    getSnapshotMock.mockResolvedValue(snap);
    render(<PromptAssetsHarness workspaceRoot="/repo/alpha" />);

    const defaultSelect = await screen.findByRole("combobox", { name: "新建会话默认预设" });
    expect(defaultSelect).toHaveTextContent("通用（无角色预设）");
    expect(screen.getByText("profile.md Frontmatter 格式无效")).toBeVisible();

    // 悬空默认预设时拨动外置指令开关传 null，避免提交失效 ID 遭后端拒保存。
    updateSettingsMock.mockResolvedValueOnce({ externalInstructionsEnabled: false, extendedPromptCacheTtl: false });
    await user.click(screen.getByRole("switch", { name: "加载外部项目指令" }));
    expect(updateSettingsMock).toHaveBeenLastCalledWith({
      defaultPresetId: null,
      externalInstructionsEnabled: false,
      extendedPromptCacheTtl: false,
    });

    // 默认预设 Select 切换失败时回滚展示并呈现错误提示。
    updateSettingsMock.mockRejectedValueOnce({
      code: "STORAGE_ERROR",
      message: "默认预设写入失败",
      retryable: false,
    });
    await user.click(defaultSelect);
    await user.click(within(screen.getByRole("listbox")).getByRole("option", { name: "安全审查员" }));
    expect(await screen.findByRole("alert")).toHaveTextContent("默认预设写入失败");
    expect(defaultSelect).toHaveTextContent("通用（无角色预设）");

    // 删除失败展示后端真实错误，点击取消关闭弹窗后同步清错不泄漏。
    deleteAssetMock.mockRejectedValueOnce({
      code: "IO_ERROR",
      message: "预设文件正在被占用",
      retryable: true,
    });
    await user.click(screen.getByRole("button", { name: "删除预设 安全审查员" }));
    const deleteDialog = screen.getByRole("dialog", { name: "删除预设「安全审查员」？" });
    await user.click(within(deleteDialog).getByRole("button", { name: "确认删除" }));
    expect(within(deleteDialog).getByRole("alert")).toHaveTextContent("预设文件正在被占用");
    await user.click(within(deleteDialog).getByRole("button", { name: "取消" }));
    expect(screen.queryByRole("dialog")).toBeNull();
    expect(screen.queryByText("预设文件正在被占用")).toBeNull();

    // 切到规则页：profile.md 诊断不串入规则栏；全局规则报错时打开只读工作区弹窗不泄漏写入错误。
    await user.click(screen.getByRole("radio", { name: "规则" }));
    expect(screen.queryByText("profile.md Frontmatter 格式无效")).toBeNull();
    saveAssetMock.mockRejectedValueOnce({
      code: "STORAGE_ERROR",
      message: "写回规则失败",
      retryable: false,
    });
    await user.click(screen.getByRole("switch", { name: "启用规则 TS 严格类型规范" }));
    expect(await screen.findByRole("alert")).toHaveTextContent("写回规则失败");

    const wsRow = within(screen.getByRole("list", { name: "工作区规则列表" }))
      .getByText("AGENTS.md 仓库规范")
      .closest("li");
    expect(wsRow).not.toBeNull();
    if (!wsRow) return;
    await user.click(within(wsRow).getByRole("button", { name: "查看" }));
    const readonlyDialog = screen.getByRole("dialog", { name: "查看工作区规则「AGENTS.md 仓库规范」" });
    expect(within(readonlyDialog).queryByRole("alert")).toBeNull();
  });

  it("顶部 SegmentedControl 完整覆盖 4 个子视图并可切入「技能」与「快捷模板」", async () => {
    const user = userEvent.setup({ delay: null });
    getSnapshotMock.mockResolvedValue(makeSnapshot({ workspaceRoot: "/repo/alpha" }));
    render(<PromptAssetsHarness workspaceRoot="/repo/alpha" />);

    const tabs = await screen.findByRole("radiogroup", { name: "指令与技能视图" });
    expect(within(tabs).getAllByRole("radio").map((r) => r.textContent)).toEqual([
      "预设与画像",
      "规则",
      "技能",
      "快捷模板",
    ]);

    await user.click(within(tabs).getByRole("radio", { name: "技能" }));
    expect(screen.getByRole("group", { name: "全局技能" })).toBeVisible();

    await user.click(within(tabs).getByRole("radio", { name: "快捷模板" }));
    expect(screen.getByRole("group", { name: "全局快捷模板" })).toBeVisible();
  });
});
