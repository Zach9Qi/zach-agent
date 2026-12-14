import { render, screen, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { describe, expect, it, vi } from "vitest";

import type { ReasoningEffort, RuntimeStatusDto } from "@/types/ipc-provider";

import { ChatWorkspace } from "../ChatWorkspace";
import { EMPTY_COMPOSER_DRAFT } from "../composer/slash-commands";
import { readyStatus, renderWorkspace } from "../tests/chat-workspace-fixtures.test.helper";
import { ModelSwitcher } from "./ModelSwitcher";

function renderStatefulSwitcher(initialStatus: RuntimeStatusDto) {
  let current = initialStatus;
  let api: ReturnType<typeof render> | null = null;
  const onSetReasoningEffort = vi.fn(async (effort: ReasoningEffort | null) => {
    current = { ...current, reasoningEffort: effort };
    api?.rerender(build());
  });
  const build = () => (
    <ModelSwitcher
      isDesktop
      runtimeStatus={current}
      onSelectModel={vi.fn().mockResolvedValue(undefined)}
      onSetReasoningEffort={onSetReasoningEffort}
      onOpenSettings={vi.fn()}
    />
  );
  api = render(build());
  return { onSetReasoningEffort, unmount: api.unmount };
}

describe("ModelSwitcher 默认思考恢复与默认模型失效引导", () => {
  it("关闭思考重开优先恢复 defaultReasoningEffort ?? high，不支持时按模型支持档位列表兜底", async () => {
    const user = userEvent.setup({ delay: null });

    // 1. defaultReasoningEffort 为 xhigh，当前曾为 low -> 关后再开恢复 xhigh
    const first = renderStatefulSwitcher({
      ...structuredClone(readyStatus),
      reasoningEffort: "low",
      defaultReasoningEffort: "xhigh",
    });
    await user.click(screen.getByRole("button", { name: "模型配置：claude-sonnet-4-5 · 低" }));
    const switch1 = within(screen.getByRole("dialog", { name: "切换模型" })).getByRole("switch", { name: "思考" });
    await user.click(switch1);
    expect(first.onSetReasoningEffort).toHaveBeenLastCalledWith(null);
    await user.click(switch1);
    expect(first.onSetReasoningEffort).toHaveBeenLastCalledWith("xhigh");
    first.unmount();

    // 2. defaultReasoningEffort 为 null（默认关闭）-> 开启时回退 "high"
    const second = renderStatefulSwitcher({
      ...structuredClone(readyStatus),
      reasoningEffort: "low",
      defaultReasoningEffort: null,
    });
    await user.click(screen.getByRole("button", { name: "模型配置：claude-sonnet-4-5 · 低" }));
    const switch2 = within(screen.getByRole("dialog", { name: "切换模型" })).getByRole("switch", { name: "思考" });
    await user.click(switch2);
    await user.click(switch2);
    expect(second.onSetReasoningEffort).toHaveBeenLastCalledWith("high");
    second.unmount();

    // 3. defaultReasoningEffort 不在当前模型支持档位中 -> 兜底模型支持列表首项（不含 high 时）
    const third = renderStatefulSwitcher({
      ...structuredClone(readyStatus),
      reasoningEffort: null,
      defaultReasoningEffort: "xhigh",
      supportedReasoningEfforts: ["low", "medium"],
    });
    await user.click(screen.getByRole("button", { name: "模型配置：claude-sonnet-4-5" }));
    await user.click(within(screen.getByRole("dialog", { name: "切换模型" })).getByRole("switch", { name: "思考" }));
    expect(third.onSetReasoningEffort).toHaveBeenLastCalledWith("low");
    third.unmount();
  });

  it("存在服务商但 manual 默认模型失效且未临时选型时展示重指定引导，临时选型后收敛", async () => {
    const user = userEvent.setup({ delay: null });
    const onOpenSettings = vi.fn();
    const onSelectActiveModel = vi.fn().mockResolvedValue(undefined);

    const { rerender } = renderWorkspace({
      runtimeStatus: {
        ...readyStatus,
        defaultModelMode: "manual",
        defaultModel: null,
        activeProfileId: null,
        activeModel: null,
      },
      onOpenSettings,
      onSelectActiveModel,
    });

    await user.click(screen.getByRole("button", { name: "模型配置：默认模型已失效" }));
    const dialog = screen.getByRole("dialog", { name: "切换模型" });
    expect(within(dialog).getByRole("status")).toHaveTextContent("原指定的默认模型已失效");
    await user.click(within(dialog).getByRole("button", { name: "前往重设" }));
    expect(onOpenSettings).toHaveBeenCalledWith("providers");

    rerender(
      <ChatWorkspace
        isDesktop
        onOpenSettings={onOpenSettings}
        runtime={{
          status: {
            ...readyStatus,
            defaultModelMode: "manual",
            defaultModel: null,
            activeProfileId: "ant-main",
            activeModel: "claude-sonnet-4-5",
          },
          loading: false,
          error: null,
          onSelectModel: onSelectActiveModel,
        }}
        conversation={{
          messages: [],
          draft: EMPTY_COMPOSER_DRAFT,
          isStreaming: false,
          error: null,
          onDraftChange: vi.fn(),
          onSend: vi.fn(),
          onStop: vi.fn(),
        }}
      />,
    );
    await user.click(screen.getByRole("button", { name: "模型配置：claude-sonnet-4-5" }));
    expect(within(screen.getByRole("dialog", { name: "切换模型" })).queryByRole("status")).toBeNull();
  });
});
