import BookOpen from "~icons/lucide/book-open";
import FileText from "~icons/lucide/file-text";
import { fireEvent, render, screen, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { describe, expect, it, vi } from "vitest";

import type { ChatStreamEvent, TraceStepDto } from "@/types/ipc-chat";
import type { TimelineStep } from "@/types/ui-chat";

import { applyStepEvent } from "./step-reducer";
import { StepTimeline } from "./StepTimeline";
import { presentTool } from "./tool-presenters";

function makeSkillCall(
  toolName: "load_skill" | "read_skill_resource",
  args: unknown,
  extra: {
    output?: string;
    displayText?: string;
    isError?: boolean;
    status?: "running" | "completed" | "error" | "cancelled";
    durationMs?: number;
  } = {},
) {
  const status = extra.status ?? (extra.isError ? "error" : "completed");
  const hasOutput = extra.output !== undefined || extra.displayText !== undefined;
  return {
    toolUseId: `tu-${toolName}`,
    toolName,
    arguments: args,
    ...(hasOutput
      ? {
          output: {
            content: extra.output !== undefined ? [{ type: "text" as const, text: extra.output }] : [],
            ...(extra.displayText !== undefined ? { displayText: extra.displayText } : {}),
            isError: extra.isError ?? false,
          },
        }
      : {}),
    ...(extra.durationMs !== undefined ? { durationMs: extra.durationMs } : {}),
    status,
  };
}

describe("技能只读工具 presenter 与时间轴 UI（T-157）", () => {
  it("load_skill 与 read_skill_resource 映射语义标题、中性 Lucide 图标，入参异常不抛错且不回退通用兜底", () => {
    const loadPlain = presentTool(makeSkillCall("load_skill", { name: "pr-review" }));
    expect(loadPlain.icon).toBe(BookOpen);
    expect(loadPlain.action).toBe("加载技能");
    expect(loadPlain.target).toBe("pr-review");
    expect(loadPlain.runningLabel).toBe("正在加载技能 pr-review");

    const loadWithMeta = presentTool(
      makeSkillCall(
        "load_skill",
        { name: "pr-review" },
        {
          output: "# PR Review\n检查边界条件",
          displayText: JSON.stringify({
            skillId: "pr-review",
            displayName: "PR 审查",
            source: "workspace",
            sourcePath: ".agents/skills/pr-review/SKILL.md",
            truncated: false,
          }),
        },
      ),
    );
    expect(loadWithMeta.action).toBe("加载技能");
    expect(loadWithMeta.target).toBe("PR 审查");
    expect(loadWithMeta.runningLabel).toBe("正在加载技能 PR 审查");

    const resPlain = presentTool(
      makeSkillCall("read_skill_resource", {
        skill: "pr-review",
        path: "references/checklist.md",
      }),
    );
    expect(resPlain.icon).toBe(FileText);
    expect(resPlain.action).toBe("读取技能参考");
    expect(resPlain.target).toBe("pr-review · references/checklist.md");
    expect(resPlain.runningLabel).toBe("正在读取技能参考 pr-review · references/checklist.md");

    for (const [name, args] of [
      ["load_skill", null],
      ["load_skill", "[REDACTED]"],
      ["read_skill_resource", { skill: 123, path: "" }],
    ] as const) {
      const p = presentTool(makeSkillCall(name, args, { status: "running" }));
      expect(p.target).toBe("");
      expect(p.action).not.toBe(name);
    }
  });

  it("展开详情区展示元信息、正文与复制功能，并正确处理截断、空体与拒绝态", async () => {
    const writeText = vi.fn().mockResolvedValue(undefined);
    Object.defineProperty(navigator, "clipboard", { value: { writeText }, configurable: true });

    const { rerender } = render(
      <section aria-label="技能详情">
        {
          presentTool(
            makeSkillCall(
              "load_skill",
              { name: "pr-review" },
              {
                output: "## Checklist\n1. Check tests\n\n[truncated: SKILL.md exceeded 256 KiB read limit]",
                displayText: JSON.stringify({
                  skillId: "pr-review",
                  displayName: "PR 审查",
                  source: "workspace",
                  sourcePath: ".agents/skills/pr-review/SKILL.md",
                  truncated: true,
                }),
              },
            ),
          ).detail
        }
      </section>,
    );
    const region = screen.getByRole("region", { name: "技能详情" });
    expect(region).toHaveTextContent("PR 审查");
    expect(region).toHaveTextContent("工作区 · .agents/skills/pr-review/SKILL.md · 已截断");
    expect(region).toHaveTextContent("Check tests");
    expect(region).toHaveTextContent("[truncated: SKILL.md exceeded 256 KiB read limit]");

    fireEvent.click(screen.getByRole("button", { name: "复制内容" }));
    await vi.waitFor(() => {
      expect(writeText).toHaveBeenCalledWith("## Checklist\n1. Check tests");
    });

    rerender(
      <section aria-label="技能详情">
        {
          presentTool(
            makeSkillCall(
              "read_skill_resource",
              { skill: "pr-review", path: "references/checklist.md" },
              {
                output: "- verify dark mode",
                displayText: JSON.stringify({
                  skillId: "pr-review",
                  displayName: "PR 审查",
                  relativePath: "references/checklist.md",
                  truncated: false,
                }),
              },
            ),
          ).detail
        }
      </section>,
    );
    expect(region).toHaveTextContent("references/checklist.md");
    expect(region).toHaveTextContent("PR 审查 (pr-review)");
    expect(region).toHaveTextContent("verify dark mode");

    rerender(
      <section aria-label="技能详情">
        {
          presentTool(
            makeSkillCall("load_skill", { name: "pr-review" }, { output: "" }),
          ).detail
        }
      </section>,
    );
    expect(region).toHaveTextContent("空指令正文");

    rerender(
      <section aria-label="技能详情">
        {
          presentTool(
            makeSkillCall("read_skill_resource", { skill: "pr-review", path: "references/empty.md" }, { output: "" }),
          ).detail
        }
      </section>,
    );
    expect(region).toHaveTextContent("空文件");

    rerender(
      <section aria-label="技能详情">
        {
          presentTool(
            makeSkillCall("load_skill", { name: "deploy-prod" }, { output: "", isError: true }),
          ).detail
        }
      </section>,
    );
    expect(region).toHaveTextContent("deploy-prod");
    expect(region).toHaveTextContent("无输出");

    rerender(
      <section aria-label="技能详情">
        {
          presentTool(
            makeSkillCall(
              "read_skill_resource",
              { skill: "pr-review", path: "scripts/run.sh" },
              { output: "已拒绝越界技能资源路径 `scripts/run.sh`", isError: true },
            ),
          ).detail
        }
      </section>,
    );
    expect(region).toHaveTextContent("scripts/run.sh");
    expect(region).toHaveTextContent("已拒绝越界技能资源路径 `scripts/run.sh`");
  });

  it("时间轴渲染：按步与过程流不显原始工具名，失败态独立露出且流式/历史完全同构", async () => {
    const user = userEvent.setup({ delay: null });
    const loadArgs = { name: "pr-review" };
    const loadOutput = {
      content: [{ type: "text" as const, text: "# 审查规范\n确认双模式截图" }],
      displayText: JSON.stringify({
        skillId: "pr-review",
        displayName: "PR 审查",
        source: "user_global",
        sourcePath: "skills/pr-review/SKILL.md",
        truncated: false,
      }),
      isError: false,
    };
    const resArgs = { skill: "pr-review", path: "references/checklist.md" };
    const resOutput = {
      content: [{ type: "text" as const, text: "1. 检查焦点环\n2. 检查暗色对比度" }],
      displayText: JSON.stringify({
        skillId: "pr-review",
        displayName: "PR 审查",
        relativePath: "references/checklist.md",
        truncated: false,
      }),
      isError: false,
    };

    const manualErrOutput = {
      content: [
        {
          type: "text" as const,
          text: "技能 `deploy-prod` (`deploy-prod`) 设为仅手动触发（manual_only），须由用户通过 `/skill:deploy-prod` 显式点名后才可加载",
        },
      ],
      isError: true,
    };
    const scriptErrOutput = {
      content: [
        {
          type: "text" as const,
          text: "已拒绝越界技能资源路径 `scripts/run.sh`：仅允许读取 `references/` 或 `assets/` 子目录下的文件",
        },
      ],
      isError: true,
    };

    const historyStep: TraceStepDto = {
      id: "iso:step:0",
      stepIndex: 0,
      toolCalls: [
        {
          toolUseId: "tu-1",
          toolName: "load_skill",
          arguments: loadArgs,
          output: loadOutput,
          durationMs: 14,
          status: "completed",
        },
        {
          toolUseId: "tu-2",
          toolName: "read_skill_resource",
          arguments: resArgs,
          output: resOutput,
          durationMs: 9,
          status: "completed",
        },
        {
          toolUseId: "tu-3",
          toolName: "load_skill",
          arguments: { name: "deploy-prod" },
          output: manualErrOutput,
          durationMs: 2,
          status: "error",
        },
        {
          toolUseId: "tu-4",
          toolName: "read_skill_resource",
          arguments: { skill: "pr-review", path: "scripts/run.sh" },
          output: scriptErrOutput,
          durationMs: 1,
          status: "error",
        },
      ],
      status: "completed",
    };

    const liveEvents = [
      { type: "tool_call_started", stepIndex: 0, toolUseId: "tu-1", toolName: "load_skill", arguments: loadArgs },
      { type: "tool_call_finished", stepIndex: 0, toolUseId: "tu-1", toolName: "load_skill", output: loadOutput, durationMs: 14 },
      { type: "tool_call_started", stepIndex: 0, toolUseId: "tu-2", toolName: "read_skill_resource", arguments: resArgs },
      { type: "tool_call_finished", stepIndex: 0, toolUseId: "tu-2", toolName: "read_skill_resource", output: resOutput, durationMs: 9 },
      {
        type: "tool_call_started",
        stepIndex: 0,
        toolUseId: "tu-3",
        toolName: "load_skill",
        arguments: { name: "deploy-prod" },
      },
      {
        type: "tool_call_finished",
        stepIndex: 0,
        toolUseId: "tu-3",
        toolName: "load_skill",
        output: manualErrOutput,
        durationMs: 2,
      },
      {
        type: "tool_call_started",
        stepIndex: 0,
        toolUseId: "tu-4",
        toolName: "read_skill_resource",
        arguments: { skill: "pr-review", path: "scripts/run.sh" },
      },
      {
        type: "tool_call_finished",
        stepIndex: 0,
        toolUseId: "tu-4",
        toolName: "read_skill_resource",
        output: scriptErrOutput,
        durationMs: 1,
      },
    ] satisfies ChatStreamEvent[];
    const liveSteps = liveEvents.reduce<TimelineStep[]>((acc, ev) => applyStepEvent(acc, "iso", ev), []);

    // 运行态过程叙事流：无报错技能合并为只读探索簇，两个报错行独立露出不被吞没
    const liveRender = render(
      <StepTimeline running status="streaming" steps={liveSteps} summary="正在生成" />,
    );
    const clusterBtn = screen.getByRole("button", { name: /^已加载 1 个技能 · 已读取 1 份技能参考/ });
    expect(clusterBtn).toHaveAttribute("aria-expanded", "false");
    expect(screen.getByRole("button", { name: /^加载技能 deploy-prod/ })).toBeVisible();
    expect(screen.getByText(/设为仅手动触发（manual_only）/, { selector: "li > p" })).toBeVisible();
    expect(screen.getByRole("button", { name: /^读取技能参考 pr-review · scripts\/run\.sh/ })).toBeVisible();
    expect(screen.getByText(/已拒绝越界技能资源路径/, { selector: "li > p" })).toBeVisible();
    liveRender.unmount();

    // 终态按步视图：实时收口与历史 DTO 渲染完全一致
    const captureTerminalView = async (steps: TimelineStep[]) => {
      const { unmount } = render(<StepTimeline status="completed" steps={steps} summary="已完成 1 步" />);
      await user.click(screen.getByRole("button", { name: /^已完成 1 步/ }));
      expect(screen.queryByText("通用工具")).toBeNull();
      expect(screen.queryByText("read_skill_resource")).toBeNull();

      const loadBtn = screen.getByRole("button", { name: /^加载技能 PR 审查/ });
      const resBtn = screen.getByRole("button", { name: /^读取技能参考 pr-review · references\/checklist\.md/ });
      await user.click(loadBtn);
      await user.click(resBtn);
      const loadRegion = screen.getByRole("region", { name: "加载技能 PR 审查 的详情" });
      const resRegion = screen.getByRole("region", {
        name: "读取技能参考 pr-review · references/checklist.md 的详情",
      });
      expect(within(loadRegion).queryByText("load_skill")).toBeNull();
      const snapshot = {
        loadRow: loadBtn.textContent,
        resRow: resBtn.textContent,
        loadDetail: loadRegion.textContent,
        resDetail: resRegion.textContent,
      };
      unmount();
      return snapshot;
    };

    expect(await captureTerminalView(liveSteps)).toEqual(await captureTerminalView([historyStep]));
  });
});
