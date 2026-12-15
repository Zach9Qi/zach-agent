import { cleanup, render, screen, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { afterEach, describe, expect, it, vi } from "vitest";

import type { ContextStatusDto } from "@/types/ipc-chat";
import type {
  EffectivePromptPreviewDto,
  GetEffectivePromptPreviewInput,
} from "@/types/ipc-prompts";

import { ContextStatusPopover } from "./ContextStatusPopover";

afterEach(cleanup);

function makeContextStatus(): ContextStatusDto {
  return {
    usedTokens: 32_000,
    breakdown: {
      systemTokens: 3_200,
      toolsTokens: 4_800,
      summaryTokens: 0,
      conversationTokens: 16_000,
      toolIoTokens: 8_000,
      mediaTokens: 0,
    },
    windowTokens: 100_000,
    windowTokensKnown: true,
    inputBudgetTokens: 90_000,
    autoCompactThresholdTokens: 76_500,
    usageSource: "exact",
    compactionRecommended: false,
    appliedMicroPrune: false,
    appliedHardTruncate: false,
  };
}

function makePreviewDto(override?: Partial<EffectivePromptPreviewDto>): EffectivePromptPreviewDto {
  return {
    cacheKey: "v1:code-assistant:trusted:auto_edit",
    requestedPresetId: "code-assistant",
    effectivePreset: {
      id: "code-assistant",
      name: "编程助手",
      description: "代码修改与排查",
      scope: "builtin",
      readonly: true,
    },
    workspaceRoot: "C:/repo/zach-agent",
    workspaceTrusted: true,
    externalInstructionsEnabled: true,
    approvalMode: "auto_edit",
    localDate: "2026-12-14",
    effectiveTools: ["read_file", "edit_file", "run_command"],
    segments: [
      {
        kind: "static",
        text: "L0 平台通用内核正文",
        estimatedTokens: 950,
        blockCount: 1,
      },
      {
        kind: "session",
        text: "L1 角色预设 + L2 工作区规则正文",
        estimatedTokens: 640,
        blockCount: 2,
      },
    ],
    turnContextPreview: "<runtime_context>\nDate: 2026-12-14\nApproval Mode: auto_edit\n</runtime_context>",
    breakdown: {
      l0CoreTokens: 950,
      presetTokens: 420,
      profileTokens: 80,
      globalRulesTokens: 100,
      workspaceRulesTokens: 120,
      skillIndexTokens: 0,
      workspaceContextTokens: 45,
      totalTokens: 1_715,
    },
    sources: [
      {
        layer: "preset_l1",
        scope: "builtin",
        sourcePath: "builtin://presets/code-assistant.md",
        originalBytes: 1280,
        keptBytes: 1280,
        truncated: false,
      },
      {
        layer: "workspace_rules_l2",
        scope: "workspace",
        sourcePath: "AGENTS.md",
        originalBytes: 4096,
        keptBytes: 2048,
        truncated: true,
      },
    ],
    diagnostics: [
      {
        severity: "warning",
        code: "WORKSPACE_RULE_TRUNCATED",
        message: "工作区规则文件超出上限，已保留前 2.0 KiB。",
        sourcePath: "AGENTS.md",
        originalBytes: 4096,
        keptBytes: 2048,
      },
    ],
    ...override,
  };
}

describe("ContextStatusPopover 与 EffectivePromptDialog 按需检视生效提示词", () => {
  it("仅在点击弹窗入口后才调用 loadPromptPreview，并严格区分 sessionId 与草稿参数", async () => {
    const user = userEvent.setup({ delay: null });
    const generalPreview = makePreviewDto({
      workspaceTrusted: false,
      diagnostics: [],
      breakdown: {
        ...makePreviewDto().breakdown,
        workspaceRulesTokens: 0,
        workspaceContextTokens: 0,
        totalTokens: 1_550,
      },
    });
    delete generalPreview.requestedPresetId;
    delete generalPreview.effectivePreset;
    const loadPromptPreview = vi
      .fn<(input: GetEffectivePromptPreviewInput) => Promise<EffectivePromptPreviewDto>>()
      .mockResolvedValueOnce(makePreviewDto())
      .mockResolvedValueOnce(generalPreview);

    // 1) 已落库会话：只传 sessionId，严禁附带 presetId/workspaceRoot/approvalMode
    const { rerender } = render(
      <ContextStatusPopover
        status={makeContextStatus()}
        previewTarget={{
          sessionId: "sess-persisted",
          presetId: "code-assistant",
          workspaceRoot: "C:/repo/zach-agent",
          approvalMode: "auto_edit",
        }}
        loadPromptPreview={loadPromptPreview}
      />,
    );

    const contextTrigger = screen.getByRole("button", { name: /上下文\s*32%/ });
    expect(loadPromptPreview).not.toHaveBeenCalled();

    // 展开上下文 Popover 本身仍不预拉取
    await user.click(contextTrigger);
    expect(loadPromptPreview).not.toHaveBeenCalled();

    const inspectBtn = screen.getByRole("button", { name: "查看生效提示词与诊断" });
    await user.click(inspectBtn);

    // Popover 收起并打开模态 Dialog，精准触发 1 次按需读取
    expect(screen.queryByRole("dialog", { name: "上下文占用" })).toBeNull();
    const promptDialog = await screen.findByRole("dialog", { name: "生效提示词与诊断" });
    expect(loadPromptPreview).toHaveBeenCalledTimes(1);
    expect(loadPromptPreview).toHaveBeenCalledWith({ sessionId: "sess-persisted" });

    // 验证概览、按层 Token（含 L2 工作区上下文）、来源清单与截断标示、双段不可变前缀折叠/复制、轮次运行时上下文及诊断展示
    const overview = within(promptDialog).getByLabelText("提示词编译概览");
    expect(within(overview).getByText("编程助手")).toBeInTheDocument();
    expect(within(overview).getByText(/C:\/repo\/zach-agent（已信任 · 已启用外置指令）/)).toBeInTheDocument();
    expect(within(overview).getByText(/标准协作 · 2026-12-14/)).toBeInTheDocument();
    expect(within(overview).getByText("3 项")).toBeInTheDocument();
    expect(within(overview).getByText("合计 1,715 tokens")).toBeInTheDocument();
    expect(within(overview).getByText("950")).toBeInTheDocument();
    const wsContextLabel = within(overview).getByText("L2 工作区上下文");
    expect(wsContextLabel.parentElement).toHaveTextContent("45");

    const sources = within(promptDialog).getByLabelText("来源文件清单");
    expect(within(sources).getByText("AGENTS.md")).toBeInTheDocument();
    expect(within(sources).getByText(/已截断（原 4\.0 KiB）/)).toBeInTheDocument();

    const segmentsSection = within(promptDialog).getByLabelText("双段不可变系统前缀");
    const staticToggle = within(segmentsSection).getByRole("button", { name: /^L0 静态内核/ });
    expect(staticToggle).toHaveAttribute("aria-expanded", "true");
    expect(within(segmentsSection).getByText("L0 平台通用内核正文")).toBeInTheDocument();

    const sessionToggle = within(segmentsSection).getByRole("button", { name: /^L1\+L2 会话前缀/ });
    expect(sessionToggle).toHaveAttribute("aria-expanded", "false");
    await user.click(sessionToggle);
    expect(sessionToggle).toHaveAttribute("aria-expanded", "true");
    expect(within(segmentsSection).getByText("L1 角色预设 + L2 工作区规则正文")).toBeInTheDocument();

    await user.click(within(segmentsSection).getByRole("button", { name: "复制L0 静态内核" }));
    expect(await within(segmentsSection).findByRole("button", { name: "已复制L0 静态内核" })).toBeInTheDocument();

    const turnContextSection = within(promptDialog).getByLabelText("轮次运行时上下文预览");
    expect(
      within(turnContextSection).getByText(
        "不进入 System Prompt，仅在变化时随用户消息增量注入，不破坏前缀缓存。",
      ),
    ).toBeInTheDocument();
    const turnContextToggle = within(turnContextSection).getByRole("button", {
      name: /^轮次运行时上下文/,
    });
    expect(turnContextToggle).toHaveAttribute("aria-expanded", "true");
    expect(within(turnContextSection).getByText(/Approval Mode: auto_edit/)).toBeVisible();
    await user.click(
      within(turnContextSection).getByRole("button", { name: "复制轮次运行时上下文" }),
    );
    expect(
      await within(turnContextSection).findByRole("button", { name: "已复制轮次运行时上下文" }),
    ).toBeInTheDocument();
    await user.click(turnContextToggle);
    expect(turnContextToggle).toHaveAttribute("aria-expanded", "false");
    await user.click(turnContextToggle);
    expect(turnContextToggle).toHaveAttribute("aria-expanded", "true");

    const diagnosticsSection = within(promptDialog).getByLabelText("提示词诊断");
    expect(within(diagnosticsSection).getByText("工作区规则文件超出上限，已保留前 2.0 KiB。")).toBeInTheDocument();

    // Escape 关闭 Dialog 并归还焦点至「上下文」触发按钮
    await user.keyboard("{Escape}");
    expect(screen.queryByRole("dialog", { name: "生效提示词与诊断" })).toBeNull();
    expect(document.activeElement).toBe(contextTrigger);

    // 2) 草稿未落库会话（sessionId: null）：传递草稿 presetId/workspaceRoot/approvalMode，且零诊断时不渲染诊断区
    rerender(
      <ContextStatusPopover
        status={makeContextStatus()}
        previewTarget={{
          sessionId: null,
          presetId: null,
          workspaceRoot: "C:/repo/draft",
          approvalMode: "read_only",
        }}
        loadPromptPreview={loadPromptPreview}
      />,
    );

    await user.click(screen.getByRole("button", { name: /上下文\s*32%/ }));
    await user.click(screen.getByRole("button", { name: "查看生效提示词与诊断" }));

    const draftDialog = await screen.findByRole("dialog", { name: "生效提示词与诊断" });
    expect(loadPromptPreview).toHaveBeenCalledTimes(2);
    expect(loadPromptPreview).toHaveBeenLastCalledWith({
      presetId: null,
      workspaceRoot: "C:/repo/draft",
      approvalMode: "read_only",
    });
    expect(within(draftDialog).getByText("通用（L0 内核）")).toBeInTheDocument();
    expect(within(draftDialog).getByText(/未信任，未加载 L2 规则/)).toBeInTheDocument();
    expect(within(draftDialog).queryByText("L2 工作区上下文")).toBeNull();
    expect(within(draftDialog).queryByLabelText("提示词诊断")).toBeNull();
  });

  it("IPC 读取失败时展示错误告警与重试按钮，重试成功恢复完整预览", async () => {
    const user = userEvent.setup({ delay: null });
    const loadPromptPreview = vi
      .fn<(input: GetEffectivePromptPreviewInput) => Promise<EffectivePromptPreviewDto>>()
      .mockRejectedValueOnce({ code: "INVALID_INPUT", message: "预览参数非法", retryable: true })
      .mockResolvedValueOnce(makePreviewDto({ diagnostics: [] }));

    render(
      <ContextStatusPopover
        status={makeContextStatus()}
        previewTarget={{ sessionId: null, presetId: "code-assistant", approvalMode: "auto_edit" }}
        loadPromptPreview={loadPromptPreview}
      />,
    );

    await user.click(screen.getByRole("button", { name: /上下文\s*32%/ }));
    await user.click(screen.getByRole("button", { name: "查看生效提示词与诊断" }));

    const dialog = await screen.findByRole("dialog", { name: "生效提示词与诊断" });
    const alert = await within(dialog).findByRole("alert");
    expect(alert).toHaveTextContent("预览参数非法");

    await user.click(within(dialog).getByRole("button", { name: "重试" }));
    expect(await within(dialog).findByLabelText("提示词编译概览")).toBeInTheDocument();
    expect(loadPromptPreview).toHaveBeenCalledTimes(2);
  });
});
