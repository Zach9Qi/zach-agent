import { act, render, screen, waitFor, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { afterEach, describe, expect, it } from "vitest";

import { App } from "./App";
import {
  resetDesktopTestEnv,
  setupDesktopMock,
  submitText,
} from "./tests/desktop-harness.test.helper";

afterEach(() => {
  resetDesktopTestEnv();
});

describe("App 桌面工作台：对话回退全链路与竞态防护", () => {
  it("回退全链路：预览失败保留转录、取消回焦、确认回填并聚焦输入框且清理 lastTerminal 缓存、首条回退保留会话与工作区", async () => {
    const user = userEvent.setup({ delay: null });
    const t1 = new Date(2026, 11, 9, 10, 0, 0).getTime();
    const t2 = new Date(2026, 11, 9, 10, 1, 0).getTime();

    const harness = setupDesktopMock({
      platform: "windows",
      apiKeyConfigured: true,
      initialSessions: [
        {
          id: "s-1",
          title: "多轮回退会话",
          model: "claude-sonnet-4-5",
          workspaceRoot: "/repo/demo",
          approvalMode: "auto_edit",
          createdAtMs: t1,
          updatedAtMs: t2,
          isActive: false,
        },
        {
          id: "s-2",
          title: "对照会话",
          model: "claude-sonnet-4-5",
          approvalMode: "auto_edit",
          createdAtMs: t1 - 10_000,
          updatedAtMs: t1 - 10_000,
          isActive: false,
        },
      ],
      initialMessages: {
        "s-1": [
          { id: "s-1:msg:0", role: "user", content: "第一轮提问", createdAtMs: t1 },
          {
            id: "s-1:msg:1",
            role: "assistant",
            content: "第一轮回答",
            createdAtMs: t2,
            status: "completed",
          },
        ],
        "s-2": [{ id: "s-2:msg:0", role: "user", content: "其他会话消息", createdAtMs: t1 }],
      },
    });
    harness.rewindPreviews = {
      "s-1:msg:2": {
        affectedFiles: [
          {
            displayPath: "src/index.ts",
            canonicalPath: "/repo/demo/src/index.ts",
            workspaceRoot: "/repo/demo",
            insideWorkspace: true,
            action: "restore",
          },
        ],
        hasTerminalExec: true,
      },
    };

    render(<App />);
    const main = screen.getByRole("main");
    expect(await within(main).findByText("第一轮回答")).toBeVisible();

    // 1. 发送第二轮并让该轮以 failed 终态结束，使 runsRef.lastTerminal 缓存该会话的失败快照。
    const composer = within(main).getByRole("textbox", { name: "输入消息" });
    await submitText(composer, "第二轮提问");
    await waitFor(() => expect(harness.channels.size).toBe(1));
    const [runId] = [...harness.channels.keys()];
    if (!runId) throw new Error("未找到活动 runId");
    const t3 = new Date(2026, 11, 9, 10, 2, 0).getTime();
    const t4 = new Date(2026, 11, 9, 10, 2, 15).getTime();
    harness.emit(runId, { sessionId: "s-1", runId, seq: 0, type: "run_started" });
    harness.emit(runId, {
      sessionId: "s-1",
      runId,
      seq: 1,
      type: "user_message_committed",
      messageId: "s-1:msg:2",
      turnSeq: 2,
      createdAtMs: t3,
    });
    // 同步 harness 持久化表中的用户消息 ID，模拟后端权威落盘。
    const persistedS1 = harness.messagesBySession.get("s-1");
    if (!persistedS1) throw new Error("未找到会话 s-1 消息列表");
    persistedS1[persistedS1.length - 1] = {
      id: "s-1:msg:2",
      role: "user",
      content: "第二轮提问",
      createdAtMs: t3,
    };
    harness.emit(runId, {
      sessionId: "s-1",
      runId,
      seq: 2,
      type: "run_finished",
      outcome: "failed",
      finishedAtMs: t4,
      usage: { inputTokens: 10, outputTokens: 0 },
      error: { code: "PROVIDER_ERROR", message: "第二轮上游超时", retryable: true },
    });

    expect(await within(main).findByRole("alert")).toHaveTextContent("第二轮上游超时");

    // 2. preview_rewind 失败时在会话内展示错误且保留当前全部消息，不打开弹窗。
    harness.failNextPreviewRewind = {
      code: "STORAGE_ERROR",
      message: "读取快照表失败",
      retryable: false,
    };
    const rewindBtnsAfterFail = within(main).getAllByRole("button", { name: "回退到此消息" });
    expect(rewindBtnsAfterFail).toHaveLength(2);
    const secondTurnRewindBtn = rewindBtnsAfterFail[1];
    if (!secondTurnRewindBtn) throw new Error("未找到第二轮回退按钮");
    await user.click(secondTurnRewindBtn);

    expect(await within(main).findByRole("alert")).toHaveTextContent("读取快照表失败");
    expect(screen.queryByRole("dialog")).toBeNull();
    expect(within(main).getByText("第二轮提问")).toBeVisible();

    // 3. 异步延迟返回 preview_rewind 后打开弹窗：默认焦点在「取消」，点击取消仍准确回焦原按钮且不调用 rewind_session。
    harness.deferNextPreviewRewind = true;
    await user.click(secondTurnRewindBtn);
    expect(secondTurnRewindBtn).toHaveFocus();
    await act(async () => {
      harness.resolveDeferredPreviewRewind?.();
      await Promise.resolve();
    });
    const dialog1 = await screen.findByRole("dialog", { name: "回退到此消息" });
    expect(within(dialog1).getByRole("button", { name: "取消" })).toHaveFocus();
    expect(within(dialog1).getByText("src/index.ts")).toBeVisible();
    expect(within(dialog1).getByText("恢复原内容")).toBeVisible();
    await user.click(within(dialog1).getByRole("button", { name: "取消" }));
    expect(screen.queryByRole("dialog")).toBeNull();
    expect(secondTurnRewindBtn).toHaveFocus();
    expect(harness.rewindSessionInputs).toHaveLength(0);

    // 4. 确认回退第二轮：消息被截断、原文回填到输入框、焦点落入输入框（不被 Dialog previousFocusRef 抢回）。
    await user.click(secondTurnRewindBtn);
    const dialog2 = await screen.findByRole("dialog", { name: "回退到此消息" });
    await user.click(within(dialog2).getByRole("button", { name: "确认回退" }));

    await waitFor(() => {
      expect(screen.queryByRole("dialog")).toBeNull();
    });
    expect(harness.rewindSessionInputs).toEqual([{ sessionId: "s-1", messageId: "s-1:msg:2" }]);
    const transcript = within(main).getByLabelText("对话记录");
    expect(within(transcript).queryByText("第二轮提问")).toBeNull();
    expect(within(transcript).getByText("第一轮回答")).toBeVisible();
    expect(composer).toHaveValue("第二轮提问");
    expect(composer).toHaveFocus();

    // 5. 切到对照会话再切回 s-1：lastTerminal 已被清理，已回退的失败轮次与报错不再复活。
    const nav = screen.getByRole("navigation", { name: "侧栏" });
    await user.click(within(nav).getByRole("button", { name: "对照会话" }));
    expect(await within(main).findByText("其他会话消息")).toBeVisible();
    await user.click(within(nav).getByRole("button", { name: "多轮回退会话" }));
    expect(await within(main).findByText("第一轮回答")).toBeVisible();
    expect(within(within(main).getByLabelText("对话记录")).queryByText("第二轮提问")).toBeNull();
    expect(within(main).queryByRole("alert")).toBeNull();

    // 6. 回退第 1 条用户消息：消息回到空态、原文回填并聚焦输入框，但保留当前会话与工作区绑定。
    const firstRewindBtn = within(main).getByRole("button", { name: "回退到此消息" });
    await user.click(firstRewindBtn);
    const dialog3 = await screen.findByRole("dialog", { name: "回退到此消息" });
    expect(within(dialog3).getByText("本次回退不涉及文件变更（仅回退对话）")).toBeVisible();
    await user.click(within(dialog3).getByRole("button", { name: "确认回退" }));

    await waitFor(() => {
      expect(screen.queryByRole("dialog")).toBeNull();
    });
    expect(within(main).getByRole("heading", { level: 1, name: "开始新对话" })).toBeVisible();
    expect(within(nav).getByRole("button", { name: "多轮回退会话" })).toBeInTheDocument();
    expect(within(main).getByRole("button", { name: /当前工作区：.*demo/ })).toBeVisible();
    expect(within(screen.getByRole("banner")).queryByText("demo")).toBeNull();
    expect(composer).toHaveValue("第一轮提问");
    expect(composer).toHaveFocus();

    // 7. 完成回退后进入设置页再返回对话：不应再次抢焦输入框。
    await user.click(within(nav).getByRole("button", { name: "设置" }));
    expect(await screen.findByRole("button", { name: "返回对话" })).toBeVisible();
    await user.click(screen.getByRole("button", { name: "返回对话" }));
    const remountedComposer = await within(screen.getByRole("main")).findByRole("textbox", {
      name: "输入消息",
    });
    expect(remountedComposer).not.toHaveFocus();
  });

  it("回退预览竞态防护：在途禁发、切设置作废迟到返回/报错、取消预览不抹除既有缺密钥报错", async () => {
    const user = userEvent.setup({ delay: null });
    const t1 = new Date(2026, 11, 9, 11, 0, 0).getTime();
    const t2 = new Date(2026, 11, 9, 11, 0, 10).getTime();

    const harness = setupDesktopMock({
      platform: "windows",
      apiKeyConfigured: false,
      initialSessions: [
        {
          id: "s-race",
          title: "竞态防护会话",
          model: "claude-sonnet-4-5",
          approvalMode: "auto_edit",
          createdAtMs: t1,
          updatedAtMs: t2,
          isActive: false,
        },
      ],
      initialMessages: {
        "s-race": [
          { id: "s-race:msg:0", role: "user", content: "初始提问", createdAtMs: t1 },
          {
            id: "s-race:msg:1",
            role: "assistant",
            content: "初始回答",
            createdAtMs: t2,
            status: "completed",
          },
        ],
      },
    });

    render(<App />);
    const main = screen.getByRole("main");
    expect(await within(main).findByText("初始回答")).toBeVisible();

    // 1. 先触发 MISSING_API_KEY 报错（保留「前往设置」横幅）。
    const composer = within(main).getByRole("textbox", { name: "输入消息" });
    await submitText(composer, "带草稿尝试发送");
    expect(await within(main).findByRole("alert")).toHaveTextContent("尚未配置 API 密钥");

    // 2. 查看回退预览后点取消：不得抹除原有的 MISSING_API_KEY 横幅。
    await user.click(within(main).getByRole("button", { name: "回退到此消息" }));
    const previewDialog = await screen.findByRole("dialog", { name: "回退到此消息" });
    await user.click(within(previewDialog).getByRole("button", { name: "取消" }));
    expect(screen.queryByRole("dialog")).toBeNull();
    expect(within(main).getByRole("alert")).toHaveTextContent("尚未配置 API 密钥");

    // 3. preview_rewind 在途期间：发送按钮禁用，且进入设置后迟到的 resolve 不得在返回后突弹旧弹窗。
    harness.deferNextPreviewRewind = true;
    await user.click(within(main).getByRole("button", { name: "回退到此消息" }));
    expect(within(main).getByRole("button", { name: "发送" })).toBeDisabled();

    const nav = screen.getByRole("navigation", { name: "侧栏" });
    await user.click(within(nav).getByRole("button", { name: "设置" }));
    expect(await screen.findByRole("button", { name: "返回对话" })).toBeVisible();
    await act(async () => {
      harness.resolveDeferredPreviewRewind?.();
      await Promise.resolve();
    });
    await user.click(screen.getByRole("button", { name: "返回对话" }));
    expect(await within(screen.getByRole("main")).findByText("初始回答")).toBeVisible();
    expect(screen.queryByRole("dialog")).toBeNull();

    // 4. preview_rewind 在途时切入设置后迟到的 reject 同样被静默作废，不篡改会话原错误。
    harness.deferNextPreviewRewind = true;
    await user.click(
      within(screen.getByRole("main")).getByRole("button", { name: "回退到此消息" }),
    );
    await user.click(within(screen.getByRole("navigation", { name: "侧栏" })).getByRole("button", { name: "设置" }));
    expect(await screen.findByRole("button", { name: "返回对话" })).toBeVisible();
    await act(async () => {
      harness.rejectDeferredPreviewRewind?.({
        code: "STORAGE_ERROR",
        message: "迟到的过期预览失败",
        retryable: false,
      });
      await Promise.resolve();
    });
    await user.click(screen.getByRole("button", { name: "返回对话" }));
    const alertAfterReturn = await within(screen.getByRole("main")).findByRole("alert");
    expect(alertAfterReturn).toHaveTextContent("尚未配置 API 密钥");
    expect(alertAfterReturn).not.toHaveTextContent("迟到的过期预览失败");
  });
});
