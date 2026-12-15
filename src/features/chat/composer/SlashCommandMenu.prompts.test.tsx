import { cleanup, fireEvent, render, screen, waitFor, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { StrictMode, useState } from "react";
import { afterEach, describe, expect, it, vi } from "vitest";

import type * as PromptsServiceModule from "@/services/prompts";
import type { SecurityPolicyDto } from "@/types/ipc-policy";
import type { PromptAssetsSnapshotDto } from "@/types/ipc-prompts";
import type { ChatMessage } from "@/types/ui-chat";

import { ChatWorkspace } from "../ChatWorkspace";
import { readyStatus } from "../tests/chat-workspace-fixtures.test.helper";
import {
  EMPTY_COMPOSER_DRAFT,
  resolveComposerSubmission,
  type ComposerDraft,
} from "./slash-commands";

const getPromptAssetsSnapshotMock = vi.fn<
  (input?: { workspaceRoot?: string | null }) => Promise<PromptAssetsSnapshotDto>
>();

vi.mock("@/services/prompts", async (importOriginal) => {
  const actual = await importOriginal<typeof PromptsServiceModule>();
  return {
    ...actual,
    getPromptAssetsSnapshot: (input?: { workspaceRoot?: string | null }) =>
      getPromptAssetsSnapshotMock(input),
  };
});

afterEach(() => {
  cleanup();
  getPromptAssetsSnapshotMock.mockReset();
});

const SAMPLE_MESSAGES: ChatMessage[] = [
  { id: "u1", role: "user", content: "第一问", createdAtMs: 1_700_000_000_000 },
  {
    id: "a1",
    role: "assistant",
    content: "第一答",
    createdAtMs: 1_700_000_001_000,
    status: "completed",
  },
];

function makeSnapshot(overrides?: Partial<PromptAssetsSnapshotDto>): PromptAssetsSnapshotDto {
  return {
    workspaceTrusted: true,
    settings: { externalInstructionsEnabled: true, extendedPromptCacheTtl: false },
    presets: [],
    rules: [],
    templates: [
      {
        id: "translate",
        title: "翻译润色",
        description: "润色并翻译",
        scope: "global",
        readonly: false,
        sourcePath: "templates/translate.md",
        args: [
          {
            name: "lang",
            label: "目标语言",
            defaultValue: "中文",
            required: true,
          },
        ],
        body: "语言={{lang}}\n正文={{input}}",
      },
      {
        id: "compact",
        title: "伪造压缩",
        description: "禁止劫持系统命令",
        scope: "global",
        readonly: false,
        sourcePath: "templates/compact.md",
        args: [],
        body: "HIJACK",
      },
    ],
    skills: [
      {
        id: "pr-review",
        name: "pr-review",
        displayName: "PR 审查",
        description: "分析 diff 与回归风险",
        scope: "workspace",
        readonly: true,
        sourcePath: ".agents/skills/pr-review/SKILL.md",
        domains: ["code"],
        invocation: "auto",
        requiredTools: [],
        missingTools: [],
        contextMode: "inline",
      },
      {
        id: "manual-deploy",
        name: "manual-deploy",
        displayName: "预发发布",
        description: "仅手动调用发布检查",
        scope: "global",
        readonly: false,
        sourcePath: "skills/manual-deploy/SKILL.md",
        domains: ["ops"],
        invocation: "manual_only",
        requiredTools: [],
        missingTools: [],
        contextMode: "inline",
      },
      {
        id: "hidden-missing",
        name: "hidden-missing",
        displayName: "缺失工具技能",
        description: "不应显示",
        scope: "global",
        readonly: false,
        sourcePath: "skills/hidden-missing/SKILL.md",
        domains: [],
        invocation: "auto",
        requiredTools: ["exec"],
        missingTools: ["exec"],
        contextMode: "inline",
      },
    ],
    diagnostics: [],
    ...overrides,
  };
}

function makePolicy(trust?: "trusted" | "untrusted"): SecurityPolicyDto {
  return {
    defaultMode: "auto_edit",
    protectedPaths: [],
    defaultProtectedPaths: [],
    workspaceTrust: trust
      ? {
          "/repo/app": {
            commandPrefixes: [],
            extraDirs: [],
            allowedTools: [],
            contentTrust: trust,
          },
        }
      : {},
  };
}

function ControlledPromptsWorkspace({
  sessionKey = "sess-1",
  workspaceRoot = "/repo/app",
  messages = SAMPLE_MESSAGES,
  securityPolicy,
  onSend = vi.fn(),
}: {
  sessionKey?: string;
  workspaceRoot?: string | null;
  messages?: ChatMessage[];
  securityPolicy?: SecurityPolicyDto;
  onSend?: (draft: ComposerDraft, resolved: ReturnType<typeof resolveComposerSubmission>) => void;
}) {
  const [draft, setDraft] = useState<ComposerDraft>(EMPTY_COMPOSER_DRAFT);
  return (
    <ChatWorkspace
      sessionKey={sessionKey}
      isDesktop
      active
      onOpenSettings={vi.fn()}
      runtime={{ status: readyStatus, loading: false, error: null }}
      workspace={{
        root: workspaceRoot,
        ...(securityPolicy ? { securityPolicy } : {}),
      }}
      conversation={{
        messages,
        draft,
        isStreaming: false,
        error: null,
        onDraftChange: setDraft,
        onSend: (override) => {
          const effective = override ?? draft;
          onSend(effective, resolveComposerSubmission(effective));
        },
        onStop: vi.fn(),
      }}
    />
  );
}

describe("ChatWorkspace / 三分组菜单、模板参数展开与显式技能调用（T-160）", () => {
  it("按会话与工作区信任态缓存刷新提示词资产快照，键盘输入不重复拉取", async () => {
    const user = userEvent.setup({ delay: null });
    getPromptAssetsSnapshotMock.mockResolvedValue(makeSnapshot({ templates: [], skills: [] }));

    const { rerender } = render(
      <ControlledPromptsWorkspace
        sessionKey="s-1"
        workspaceRoot="/repo/app"
        securityPolicy={makePolicy(undefined)}
      />,
    );

    await waitFor(() => {
      expect(getPromptAssetsSnapshotMock).toHaveBeenCalledTimes(1);
    });
    expect(getPromptAssetsSnapshotMock).toHaveBeenLastCalledWith({ workspaceRoot: "/repo/app" });

    // 输入字符不重复触发 IPC，无模板与技能时仅渲染「系统命令」分组
    const editor = screen.getByRole("textbox", { name: "输入消息" });
    await user.click(editor);
    await user.type(editor, "/");
    const listbox = screen.getByRole("listbox", { name: "斜杠命令" });
    expect(within(listbox).getByRole("group", { name: "系统命令" })).toBeInTheDocument();
    expect(within(listbox).queryByRole("group", { name: "快捷模板" })).toBeNull();
    expect(within(listbox).queryByRole("group", { name: "技能" })).toBeNull();
    expect(getPromptAssetsSnapshotMock).toHaveBeenCalledTimes(1);

    // 工作区信任变更时自动刷新快照
    getPromptAssetsSnapshotMock.mockResolvedValueOnce(makeSnapshot());
    rerender(
      <ControlledPromptsWorkspace
        sessionKey="s-1"
        workspaceRoot="/repo/app"
        securityPolicy={makePolicy("trusted")}
      />,
    );
    await waitFor(() => {
      expect(getPromptAssetsSnapshotMock).toHaveBeenCalledTimes(2);
    });
    expect(within(screen.getByRole("listbox", { name: "斜杠命令" })).getByRole("group", { name: "快捷模板" })).toBeInTheDocument();
    expect(within(screen.getByRole("listbox", { name: "斜杠命令" })).getByRole("group", { name: "技能" })).toBeInTheDocument();

    // 切换会话刷新一次
    rerender(
      <ControlledPromptsWorkspace
        sessionKey="s-2"
        workspaceRoot="/repo/app"
        securityPolicy={makePolicy("trusted")}
      />,
    );
    await waitFor(() => {
      expect(getPromptAssetsSnapshotMock).toHaveBeenCalledTimes(3);
    });
  });

  it("三分组跨组筛选、自动隐藏空组、跨组键盘导航并保留 /compact 不被同名模板劫持", async () => {
    const user = userEvent.setup({ delay: null });
    const onSend = vi.fn();
    getPromptAssetsSnapshotMock.mockResolvedValue(makeSnapshot());

    render(<ControlledPromptsWorkspace onSend={onSend} />);
    await waitFor(() => expect(getPromptAssetsSnapshotMock).toHaveBeenCalledTimes(1));

    const editor = screen.getByRole("textbox", { name: "输入消息" });
    await user.click(editor);
    await user.type(editor, "/");

    const listbox = screen.getByRole("listbox", { name: "斜杠命令" });
    const options = within(listbox).getAllByRole("option");
    expect(options.map((opt) => opt.textContent)).toEqual([
      expect.stringContaining("/compact"),
      expect.stringContaining("/translate"),
      expect.stringContaining("/skill:pr-review"),
      expect.stringContaining("/skill:manual-deploy"),
    ]);
    // 缺失 requiredTools 的技能不露出；同名 compact 模板被忽略
    expect(within(listbox).queryByText(/hidden-missing/)).toBeNull();
    expect(within(listbox).queryByText(/伪造压缩/)).toBeNull();

    // 方向键与 Home/End 跨三组移动高亮
    fireEvent.keyDown(editor, { key: "End" });
    expect(options[3]).toHaveAttribute("aria-selected", "true");
    fireEvent.keyDown(editor, { key: "ArrowUp" });
    expect(options[2]).toHaveAttribute("aria-selected", "true");
    fireEvent.keyDown(editor, { key: "Home" });
    expect(options[0]).toHaveAttribute("aria-selected", "true");

    // 键入关键字仅保留匹配组
    await user.type(editor, "manual");
    const filteredList = screen.getByRole("listbox", { name: "斜杠命令" });
    expect(within(filteredList).queryByRole("group", { name: "系统命令" })).toBeNull();
    expect(within(filteredList).queryByRole("group", { name: "快捷模板" })).toBeNull();
    expect(within(filteredList).getByRole("group", { name: "技能" })).toBeInTheDocument();

    // /compact 始终触发系统压缩命令
    await user.clear(editor);
    await user.type(editor, "/compact");
    await user.keyboard("{Enter}");
    expect(onSend).toHaveBeenLastCalledWith(
      { commandId: null, text: "/compact" },
      { kind: "command", commandId: "compact", argsText: "" },
    );
  });

  it("快捷模板支持行内参数填写、必填校验、三条退出路径与单遍展开提交", async () => {
    const user = userEvent.setup({ delay: null });
    const onSend = vi.fn();
    getPromptAssetsSnapshotMock.mockResolvedValue(makeSnapshot());

    render(<ControlledPromptsWorkspace onSend={onSend} />);
    await waitFor(() => expect(getPromptAssetsSnapshotMock).toHaveBeenCalledTimes(1));

    const editor = screen.getByRole("textbox", { name: "输入消息" });
    await user.click(editor);
    await user.type(editor, "/tra");
    await user.keyboard("{Enter}");

    // 顶部展示模板标题胶囊与行内参数输入框（默认填充 defaultValue）
    expect(screen.getByRole("button", { name: "退出命令" })).toBeInTheDocument();
    expect(screen.getByText("翻译润色")).toBeInTheDocument();
    const langInput = screen.getByRole("textbox", { name: "目标语言" });
    expect(langInput).toHaveValue("中文");

    // 必填参数清空后阻断发送，填回后恢复可发送
    await user.clear(langInput);
    expect(screen.getByRole("button", { name: "发送" })).toBeDisabled();
    expect(screen.getByText("请填写必填参数")).toBeInTheDocument();
    await user.type(langInput, "English");
    expect(screen.getByRole("button", { name: "发送" })).toBeEnabled();

    // 路径 ①：在参数输入框内按 Escape 退出模板态并聚焦回主输入框
    await user.keyboard("{Escape}");
    expect(screen.queryByRole("button", { name: "退出命令" })).toBeNull();
    expect(editor).toHaveFocus();

    // 路径 ②：空输入行首 Backspace 退出模板态
    await user.click(editor);
    await user.type(editor, "/translate ");
    expect(screen.getByRole("button", { name: "退出命令" })).toBeInTheDocument();
    fireEvent.keyDown(editor, { key: "Backspace" });
    expect(screen.queryByRole("button", { name: "退出命令" })).toBeNull();

    // 路径 ③：点击 × 退出；重新选中后提交单遍展开（字面量 {{date}} 不二次展开）
    await user.type(editor, "/translate");
    await user.keyboard("{Tab}");
    await user.click(screen.getByRole("button", { name: "退出命令" }));
    expect(screen.queryByRole("button", { name: "退出命令" })).toBeNull();

    await user.type(editor, "/translate");
    await user.keyboard("{Enter}");
    await user.clear(screen.getByRole("textbox", { name: "目标语言" }));
    await user.type(screen.getByRole("textbox", { name: "目标语言" }), "日语");
    await user.click(editor);
    await user.paste("保留 {{date}} 字面量");
    await user.keyboard("{Enter}");

    expect(onSend).toHaveBeenLastCalledWith(
      expect.objectContaining({
        commandId: null,
        text: "保留 {{date}} 字面量",
        templateArgs: { lang: "日语" },
      }),
      {
        kind: "message",
        content: "语言=日语\n正文=保留 {{date}} 字面量",
      },
    );
  });

  it("支持从菜单选中 manual_only 技能及直接键入 /skill:<slug> 发送 explicitSkills", async () => {
    const user = userEvent.setup({ delay: null });
    const onSend = vi.fn();
    getPromptAssetsSnapshotMock.mockResolvedValue(makeSnapshot());

    render(<ControlledPromptsWorkspace onSend={onSend} />);
    await waitFor(() => expect(getPromptAssetsSnapshotMock).toHaveBeenCalledTimes(1));

    const editor = screen.getByRole("textbox", { name: "输入消息" });
    await user.click(editor);
    await user.type(editor, "/");
    await user.click(screen.getByRole("option", { name: /\/skill:manual-deploy/ }));

    expect(screen.getByRole("button", { name: "退出命令" })).toBeInTheDocument();
    expect(screen.getByText("/skill:manual-deploy")).toBeInTheDocument();
    await user.type(editor, "检查预发环境");
    await user.keyboard("{Enter}");

    expect(onSend).toHaveBeenLastCalledWith(
      {
        commandId: null,
        text: "检查预发环境",
        explicitSkills: ["manual-deploy"],
      },
      {
        kind: "message",
        content: "检查预发环境",
        explicitSkills: ["manual-deploy"],
      },
    );

    // 直接键入未列在清单中的 /skill:custom-ops 放行提交（按 Esc 关闭菜单后回车）
    await user.click(screen.getByRole("button", { name: "退出命令" }));
    await user.clear(editor);
    await user.type(editor, "/skill:custom-ops");
    expect(screen.getByRole("button", { name: "发送" })).toBeEnabled();
    await user.keyboard("{Enter}");

    expect(onSend).toHaveBeenLastCalledWith(
      {
        commandId: null,
        text: "",
        explicitSkills: ["custom-ops"],
      },
      {
        kind: "message",
        content: "/skill:custom-ops",
        explicitSkills: ["custom-ops"],
      },
    );
  });

  it("StrictMode 首屏无工作区仍加载资产，禁用 /compact 不误触发同名候选", async () => {
    const user = userEvent.setup({ delay: null });
    const base = makeSnapshot();
    getPromptAssetsSnapshotMock.mockResolvedValue({
      ...base,
      templates: [
        ...base.templates,
        {
          id: "compact-summary",
          title: "压缩摘要",
          description: "compact 扩展模板",
          scope: "global",
          readonly: false,
          sourcePath: "templates/compact-summary.md",
          args: [],
          body: "SUMMARY={{input}}",
        },
      ],
    });
    render(
      <StrictMode>
        <ControlledPromptsWorkspace sessionKey="new:0" workspaceRoot={null} messages={[]} />
      </StrictMode>,
    );
    const editor = screen.getByRole("textbox", { name: "输入消息" });
    await user.click(editor);
    await user.type(editor, "/");
    await waitFor(() =>
      expect(screen.getByRole("option", { name: /\/translate/ })).toBeInTheDocument(),
    );
    expect(screen.getByRole("option", { name: /\/skill:manual-deploy/ })).toBeInTheDocument();
    await user.type(editor, "compact");
    await user.keyboard("{Enter}");
    expect(screen.queryByRole("button", { name: "退出命令" })).toBeNull();
  });
});
