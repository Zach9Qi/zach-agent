import { fireEvent, render, screen, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { useState } from "react";
import { afterEach, describe, expect, it, vi } from "vitest";

import type { PendingImageAttachment } from "@/types/ui-chat";

import { ChatWorkspace } from "../ChatWorkspace";
import { readyStatus } from "../tests/chat-workspace-fixtures.test.helper";
import type { ComposerDraft } from "./slash-commands";

const SAMPLE_PNG_B64 =
  "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAQAAAC1HAwCAAAAC0lEQVR42mP8/x8AAwMCAO+X2dIAAAAASUVORK5CYII=";
const SAMPLE_SHA = "b".repeat(64);

type ComposerTauriWindow = Window & {
  isTauri?: boolean;
  __TAURI_INTERNALS__?: {
    convertFileSrc: (filePath: string, protocol?: string) => string;
    invoke: (cmd: string, args?: Record<string, unknown>) => Promise<unknown>;
  };
};

afterEach(() => {
  const win = window as ComposerTauriWindow;
  delete win.isTauri;
  delete win.__TAURI_INTERNALS__;
  vi.restoreAllMocks();
});

function makePending(idx: number): PendingImageAttachment {
  return {
    id: `pending-${idx}`,
    source: "inline",
    mediaType: "image/png",
    base64Data: SAMPLE_PNG_B64,
    byteSize: 512,
    previewUrl: `data:image/png;base64,${SAMPLE_PNG_B64}#${idx}`,
  };
}

function ComposerHarness({
  initialDraft,
  onSend = vi.fn(),
}: {
  initialDraft: ComposerDraft;
  onSend?: (draft: ComposerDraft) => void;
}) {
  const [draft, setDraft] = useState<ComposerDraft>(initialDraft);
  return (
    <ChatWorkspace
      sessionKey="sess-chips"
      isDesktop
      runtime={{ status: readyStatus, loading: false, error: null }}
      conversation={{
        sessionId: "sess-chips",
        messages: [],
        draft,
        isStreaming: false,
        error: null,
        onDraftChange: setDraft,
        onSend: () => onSend(draft),
        onStop: vi.fn(),
      }}
      onOpenSettings={vi.fn()}
    />
  );
}

describe("ChatComposer 行内图片胶囊、# 待发选图菜单与联动灯箱（T-144）", () => {
  it("手打「图1」保持普通文本，点击待发缩略图插入原子胶囊，支持双向悬停高亮、点击开无底栏灯箱与删图重编号", async () => {
    const user = userEvent.setup({ delay: null });
    const onSend = vi.fn();
    render(
      <ComposerHarness
        initialDraft={{
          commandId: null,
          text: "",
          attachments: [makePending(1), makePending(2)],
        }}
        onSend={onSend}
      />,
    );

    const editor = screen.getByRole("textbox", { name: "输入消息" });
    await user.click(editor);
    await user.type(editor, "手打图1不变，对比");
    expect(within(editor).queryByRole("button")).toBeNull();

    // 点击待发缩略图 1 与 2 插入原子胶囊
    await user.click(screen.getByRole("button", { name: "插入图 1" }));
    await user.type(editor, "和");
    await user.click(screen.getByRole("button", { name: "插入图 2" }));

    const chip1 = within(editor).getByRole("button", { name: "查看图 1" });
    const chip2 = within(editor).getByRole("button", { name: "查看图 2" });
    const thumb1 = screen.getByRole("button", { name: "插入图 1" });
    const thumb2 = screen.getByRole("button", { name: "插入图 2" });

    // 悬停胶囊 -> 高亮对应缩略图；悬停缩略图 -> 高亮对应胶囊
    await user.hover(chip2);
    expect(thumb2).toHaveAttribute("data-active", "true");
    expect(thumb1).not.toHaveAttribute("data-active");
    await user.unhover(chip2);
    expect(thumb2).not.toHaveAttribute("data-active");

    await user.hover(thumb1);
    expect(chip1).toHaveAttribute("data-active", "true");
    expect(chip2).not.toHaveAttribute("data-active");
    await user.unhover(thumb1);

    // 点击输入舱胶囊打开灯箱大图，且无多余底部「关闭」按钮
    await user.click(chip2);
    const dialog = await screen.findByRole("dialog");
    expect(within(dialog).getByRole("heading", { name: "图 2" })).toBeInTheDocument();
    expect(within(dialog).getByRole("img", { name: "图 2" })).toHaveAttribute(
      "src",
      `data:image/png;base64,${SAMPLE_PNG_B64}#2`,
    );
    expect(within(dialog).queryByRole("button", { name: "关闭" })).toBeNull();
    await user.click(within(dialog).getByRole("button", { name: "关闭对话框" }));
    expect(screen.queryByRole("dialog")).toBeNull();

    // 移除第 1 张图后：图 1 胶囊清理，原图 2 胶囊自动重编为图 1，提交时序列化为新序号
    await user.click(screen.getByRole("button", { name: "移除图 1" }));
    expect(within(editor).queryByRole("button", { name: "查看图 2" })).toBeNull();
    expect(within(editor).getByRole("button", { name: "查看图 1" })).toBeInTheDocument();

    await user.click(screen.getByRole("button", { name: "发送" }));
    expect(onSend).toHaveBeenCalledWith(
      expect.objectContaining({
        text: "手打图1不变，对比 和图 1 ",
      }),
    );
  });

  it("键入 # 弹出待发选图菜单，支持键盘导航/筛选/Escape/选中替换胶囊与整块 Backspace 删除", async () => {
    const user = userEvent.setup({ delay: null });
    const onSend = vi.fn();
    render(
      <ComposerHarness
        initialDraft={{
          commandId: null,
          text: "",
          attachments: [makePending(1), makePending(2)],
        }}
        onSend={onSend}
      />,
    );

    const editor = screen.getByRole("textbox", { name: "输入消息" });
    await user.click(editor);
    await user.type(editor, "看下#");

    const listbox = screen.getByRole("listbox", { name: "选择待发图片" });
    const options = within(listbox).getAllByRole("option");
    expect(options).toHaveLength(2);
    expect(options[0]).toHaveAttribute("aria-selected", "true");
    expect(screen.getByRole("button", { name: "插入图 1" })).toHaveAttribute("data-active", "true");

    // 方向键切换高亮同时联动缩略图，按 Enter 替换 # 为图 2 胶囊而不触发发送
    fireEvent.keyDown(editor, { key: "ArrowDown" });
    expect(options[1]).toHaveAttribute("aria-selected", "true");
    expect(screen.getByRole("button", { name: "插入图 2" })).toHaveAttribute("data-active", "true");

    await user.keyboard("{Enter}");
    expect(onSend).not.toHaveBeenCalled();
    expect(screen.queryByRole("listbox", { name: "选择待发图片" })).toBeNull();
    expect(within(editor).getByRole("button", { name: "查看图 2" })).toBeInTheDocument();

    // 键入 #1 过滤仅剩图 1，按 Escape 关闭菜单后保持普通文本
    await user.type(editor, "#1");
    const filtered = within(screen.getByRole("listbox", { name: "选择待发图片" })).getAllByRole("option");
    expect(filtered).toHaveLength(1);
    expect(filtered[0]).toHaveTextContent("图 1");

    await user.keyboard("{Escape}");
    expect(screen.queryByRole("listbox", { name: "选择待发图片" })).toBeNull();

    // 再删掉 "#1" 与自动空格，紧邻图 2 胶囊按一次 Backspace 整块删除胶囊
    await user.keyboard("{Backspace}{Backspace}{Backspace}");
    expect(within(editor).getByRole("button", { name: "查看图 2" })).toBeInTheDocument();
    await user.keyboard("{Backspace}");
    expect(within(editor).queryByRole("button", { name: "查看图 2" })).toBeNull();
    expect(editor).toHaveTextContent("看下");
    // 悬停 [图 2] 胶囊时直接按 Backspace 删除胶囊，卸载后缩略图高亮立即清除不滞留
    await user.type(editor, "a");
    await user.keyboard("{Backspace}");
    await user.click(screen.getByRole("button", { name: "插入图 2" }));
    const chip2Again = within(editor).getByRole("button", { name: "查看图 2" });
    await user.hover(chip2Again);
    expect(screen.getByRole("button", { name: "插入图 2" })).toHaveAttribute("data-active", "true");
    await user.keyboard("{Backspace}{Backspace}");
    expect(within(editor).queryByRole("button", { name: "查看图 2" })).toBeNull();
    expect(screen.getByRole("button", { name: "插入图 2" })).not.toHaveAttribute("data-active");
  });

  it("空输入舱启动中文 IME 合成时立即隐藏占位文案，取消合成恢复占位、上屏后保持隐藏并提交正文", () => {
    render(
      <ComposerHarness
        initialDraft={{
          commandId: null,
          text: "",
        }}
      />,
    );

    const editor = screen.getByRole("textbox", { name: "输入消息" });
    expect(screen.getByText("输入消息…")).toBeInTheDocument();

    // 1. 开始 IME 合成（输入拼音未上屏）-> 占位文案立即隐藏
    fireEvent.compositionStart(editor);
    expect(screen.queryByText("输入消息…")).toBeNull();

    // 2. 取消合成（内容仍为空）-> 占位文案恢复
    fireEvent.compositionEnd(editor);
    expect(screen.getByText("输入消息…")).toBeInTheDocument();

    // 3. 再次合成并上屏“你好” -> 占位保持隐藏且正文落入编辑器
    fireEvent.compositionStart(editor);
    expect(screen.queryByText("输入消息…")).toBeNull();
    editor.textContent = "你好";
    fireEvent.compositionEnd(editor);
    expect(screen.queryByText("输入消息…")).toBeNull();
    expect(editor).toHaveTextContent("你好");
  });

  it("输入舱待发胶囊（含 blob_ref 与 inline）打开灯箱时补齐 source 与标题建议名支持复制/下载", async () => {
    const user = userEvent.setup({ delay: null });
    const invoke = vi.fn<(cmd: string, args?: Record<string, unknown>) => Promise<unknown>>(async (cmd) => {
      if (cmd === "save_image") return { saved: true };
      if (cmd === "get_prompt_assets_snapshot") {
        return {
          presets: [],
          rules: [],
          skills: [],
          templates: [],
          diagnostics: [],
          externalInstructionsEnabled: true,
        };
      }
      return undefined;
    });
    const win = window as ComposerTauriWindow;
    win.isTauri = true;
    win.__TAURI_INTERNALS__ = {
      convertFileSrc: (filePath: string, protocol = "asset") => `http://${protocol}.localhost/${filePath}`,
      invoke: (cmd, args) => invoke(cmd, args),
    };

    const blobPending: PendingImageAttachment = {
      id: "pending-blob",
      source: "blob_ref",
      sha256: SAMPLE_SHA,
      mediaType: "image/png",
      width: 320,
      height: 240,
      byteSize: 2048,
    };
    const inlinePending = makePending(2);

    render(
      <ComposerHarness
        initialDraft={{
          commandId: null,
          text: "",
          attachments: [blobPending, inlinePending],
        }}
      />,
    );

    const editor = screen.getByRole("textbox", { name: "输入消息" });
    await user.click(screen.getByRole("button", { name: "插入图 1" }));
    await user.click(screen.getByRole("button", { name: "插入图 2" }));

    // 1. blob_ref 待发胶囊 -> 灯箱复制/下载传 kind: "blob_ref" 与 suggestedName: "图 1"
    await user.click(within(editor).getByRole("button", { name: "查看图 1" }));
    const blobDialog = await screen.findByRole("dialog");
    await user.click(within(blobDialog).getByRole("button", { name: "复制图片" }));
    expect(invoke).toHaveBeenCalledWith("copy_image", {
      input: { source: { kind: "blob_ref", sha256: SAMPLE_SHA } },
    });
    await user.click(within(blobDialog).getByRole("button", { name: "下载图片" }));
    expect(invoke).toHaveBeenCalledWith("save_image", {
      input: { source: { kind: "blob_ref", sha256: SAMPLE_SHA }, suggestedName: "图 1" },
    });
    await user.click(within(blobDialog).getByRole("button", { name: "关闭对话框" }));

    // 2. inline 待发胶囊 -> 灯箱复制/下载传 kind: "inline" 与 suggestedName: "图 2"
    await user.click(within(editor).getByRole("button", { name: "查看图 2" }));
    const inlineDialog = await screen.findByRole("dialog");
    await user.click(within(inlineDialog).getByRole("button", { name: "复制图片" }));
    expect(invoke).toHaveBeenCalledWith("copy_image", {
      input: { source: { kind: "inline", mediaType: "image/png", base64Data: SAMPLE_PNG_B64 } },
    });
    await user.click(within(inlineDialog).getByRole("button", { name: "下载图片" }));
    expect(invoke).toHaveBeenCalledWith("save_image", {
      input: {
        source: { kind: "inline", mediaType: "image/png", base64Data: SAMPLE_PNG_B64 },
        suggestedName: "图 2",
      },
    });
  });
});
