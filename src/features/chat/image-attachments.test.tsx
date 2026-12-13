import { render, screen, waitFor, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { useState } from "react";
import { afterEach, describe, expect, it, vi } from "vitest";

import type { AttachmentDataDto, PickedImageFilesDto, SessionAttachmentDto } from "@/types/ipc-chat";
import type { RuntimeStatusDto } from "@/types/ipc-provider";
import type { ChatMessage, PendingImageAttachment } from "@/types/ui-chat";

import { ChatWorkspace } from "./ChatWorkspace";
import { plainDraft, type ComposerDraft } from "./composer/slash-commands";
import { readyStatus } from "./tests/chat-workspace-fixtures.test.helper";

const SAMPLE_PNG_B64 =
  "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAQAAAC1HAwCAAAAC0lEQVR42mP8/x8AAwMCAO+X2dIAAAAASUVORK5CYII=";
const SAMPLE_DATA_URL = `data:image/png;base64,${SAMPLE_PNG_B64}`;

function makeAttachment(overrides?: Partial<SessionAttachmentDto>): SessionAttachmentDto {
  return {
    id: "att-1",
    seqNo: 1,
    messageSeq: 0,
    filename: "screen.png",
    mediaType: "image/png",
    byteSize: 2048,
    width: 1200,
    height: 800,
    createdAtMs: 1_700_000_000_000,
    ...overrides,
  };
}

function makePending(idx: number): PendingImageAttachment {
  return {
    id: `p-${idx}`,
    filename: `shot-${idx}.png`,
    mediaType: "image/png",
    base64Data: SAMPLE_PNG_B64,
    width: 400,
    height: 300,
    byteSize: 1024,
    previewUrl: SAMPLE_DATA_URL,
  };
}

interface ChannelPacket {
  index: number;
  message?: unknown;
  end?: true;
}

type TauriTestWindow = Omit<Window, "__TAURI_EVENT_PLUGIN_INTERNALS__"> & {
  isTauri?: boolean;
  __TAURI_EVENT_PLUGIN_INTERNALS__?: { unregisterListener: (event: string, eventId: number) => void };
  __TAURI_INTERNALS__?: {
    invoke: (cmd: string, args?: Record<string, unknown>) => Promise<unknown>;
    transformCallback: (cb?: (payload: ChannelPacket) => void) => number;
    unregisterCallback: (id: number) => void;
    convertFileSrc: (filePath: string, protocol?: string) => string;
    metadata: { currentWindow: { label: string }; currentWebview: { label: string; windowLabel: string } };
  };
};

function installMockTauri(options?: {
  attachmentData?: Record<string, AttachmentDataDto>;
  pickedImages?: PickedImageFilesDto[];
  readImages?: PickedImageFilesDto[];
}) {
  const calls: string[] = [];
  const callbacks = new Map<number, (payload: unknown) => void>();
  const eventListeners = new Map<string, Map<number, number>>();
  const pickedQueue = [...(options?.pickedImages ?? [])];
  const readQueue = [...(options?.readImages ?? [])];
  let nextCbId = 1;
  let nextEvId = 1;

  const win = window as TauriTestWindow;
  win.isTauri = true;
  win.__TAURI_EVENT_PLUGIN_INTERNALS__ = {
    unregisterListener(ev, evId) { eventListeners.get(ev)?.delete(evId); },
  };
  win.__TAURI_INTERNALS__ = {
    async invoke(cmd, args = {}) {
      calls.push(cmd);
      if (cmd === "get_attachment_data") {
        const input = args.input as { attachmentId?: string } | undefined;
        return (input?.attachmentId && options?.attachmentData?.[input.attachmentId]) || { status: "missing" };
      }
      if (cmd === "pick_image_files") return pickedQueue.shift() ?? { files: [], rejectedCount: 0 };
      if (cmd === "read_image_files") return readQueue.shift() ?? { files: [], rejectedCount: 0 };
      if (cmd === "plugin:event|listen") {
        const ev = String(args.event);
        const evId = nextEvId++;
        let bucket = eventListeners.get(ev);
        if (!bucket) { bucket = new Map(); eventListeners.set(ev, bucket); }
        bucket.set(evId, Number(args.handler));
        return evId;
      }
      if (cmd === "plugin:event|unlisten") eventListeners.get(String(args.event))?.delete(Number(args.eventId));
      return undefined;
    },
    transformCallback(cb) {
      const id = nextCbId++;
      if (cb) callbacks.set(id, cb as (payload: unknown) => void);
      return id;
    },
    unregisterCallback(id) { callbacks.delete(id); },
    convertFileSrc: (filePath, protocol = "asset") => `http://${protocol}.localhost/${encodeURIComponent(filePath)}`,
    metadata: { currentWindow: { label: "main" }, currentWebview: { label: "main", windowLabel: "main" } },
  };

  return {
    calls,
    emitDragDrop(event: "tauri://drag-enter" | "tauri://drag-drop" | "tauri://drag-leave", payload?: unknown) {
      for (const [evId, cbId] of eventListeners.get(event) ?? []) {
        callbacks.get(cbId)?.({ event, id: evId, payload });
      }
    },
  };
}

afterEach(() => {
  const win = window as TauriTestWindow;
  delete win.isTauri;
  delete win.__TAURI_INTERNALS__;
  delete win.__TAURI_EVENT_PLUGIN_INTERNALS__;
});

describe("ChatWorkspace 多模态交互：@/# 浮层、跳过 code/pre/a、双向高亮与灯箱", () => {
  function StatefulWorkspace({
    sessionKey = "sess-1",
    initialMessages,
    initialDraft = plainDraft(""),
    runtimeStatus = readyStatus,
    onSend = vi.fn(),
    onDraftRecord,
  }: {
    sessionKey?: string;
    initialMessages: ChatMessage[];
    initialDraft?: ComposerDraft;
    runtimeStatus?: RuntimeStatusDto;
    onSend?: () => void;
    onDraftRecord?: (draft: ComposerDraft) => void;
  }) {
    const [draft, setDraft] = useState<ComposerDraft>(initialDraft);
    return (
      <ChatWorkspace
        sessionKey={sessionKey}
        isDesktop
        runtime={{ status: runtimeStatus, loading: false, error: null }}
        conversation={{
          sessionId: sessionKey,
          messages: initialMessages,
          draft,
          isStreaming: false,
          error: null,
          onDraftChange: (next) => {
            setDraft(next);
            onDraftRecord?.(next);
          },
          onSend,
          onStop: vi.fn(),
        }}
        onOpenSettings={vi.fn()}
      />
    );
  }

  it("渲染纯图气泡（无空 <p>）、缺失占位、助手跳过 code/pre/a 的 #N 芯片、双向高亮与 Dialog 灯箱", async () => {
    const user = userEvent.setup({ delay: null });
    const att1 = makeAttachment({ id: "att-1", seqNo: 1, filename: "ui.png" });
    const att2 = makeAttachment({ id: "att-2", seqNo: 2, filename: "old.png" });
    const mock = installMockTauri({
      attachmentData: {
        "att-1": { status: "active", dataUrl: SAMPLE_DATA_URL },
      },
    });

    const messages: ChatMessage[] = [
      { id: "u1", role: "user", content: "", createdAtMs: 1, attachments: [att1, att2] },
      { id: "u2", role: "user", content: "结合 #1 和 #2 分析", createdAtMs: 2 },
      {
        id: "a1",
        role: "assistant",
        content: [
          "请看 #1 与已清理的 #2，忽略不存在的 #9。",
          "",
          "行内代码 `#1` 与链接 [查看 #1](https://example.com) 不应转芯片。",
          "",
          "```txt",
          "#1 inside fence",
          "```",
        ].join("\n"),
        status: "completed",
        createdAtMs: 3,
      },
    ];

    const recordedDrafts: ComposerDraft[] = [];
    render(<StatefulWorkspace initialMessages={messages} onDraftRecord={(d) => recordedDrafts.push(d)} />);

    // 1. 纯图用户气泡不含正文 <p> 且展示已清理或缺失占位
    const firstThumbs = await screen.findAllByRole("button", { name: "查看图片 #1 ui.png" });
    expect(firstThumbs[0]?.parentElement?.parentElement?.querySelector("p")).toBeNull();
    expect(await screen.findByText("#2 old.png · 已清理或缺失")).toBeInTheDocument();

    // 2. 助手 Markdown 仅将正文已知 #1/#2 转为芯片，跳过 inline code、pre 与 a，且忽略未知 #9
    const article = screen.getByRole("article");
    const assistantChips = within(article).getAllByRole("button", { name: /^(查看)?图片 #/ });
    expect(assistantChips.map((el) => el.textContent)).toEqual(["#1", "#2"]);
    expect(document.querySelector("code")?.querySelector("button")).toBeNull();
    expect(document.querySelector("pre")?.querySelector("button")).toBeNull();
    expect(document.querySelector("a")?.querySelector("button")).toBeNull();

    // 3. 悬停并点击活跃 #1 芯片打开 Dialog 灯箱，点击“引用 #1”收集至 referencedAttachmentIds
    await user.hover(assistantChips[0] as HTMLElement);

    // 4. 点击活跃 #1 芯片打开 Dialog 灯箱，且缓存 dataUrl 不重复 IPC；点击“引用 #1”收集至 referencedAttachmentIds
    await user.click(assistantChips[0] as HTMLElement);
    const dialog = await screen.findByRole("dialog");
    expect(within(dialog).getByText("#1 ui.png")).toBeInTheDocument();
    expect(within(dialog).getByText("1200 × 800 · 2 KB")).toBeInTheDocument();
    await waitFor(() => {
      expect(within(dialog).getByRole("img", { name: "ui.png" })).toHaveAttribute("src", SAMPLE_DATA_URL);
    });
    expect(mock.calls.filter((cmd) => cmd === "get_attachment_data")).toHaveLength(2);

    await user.click(within(dialog).getByRole("button", { name: "引用 #1" }));
    expect(recordedDrafts.at(-1)?.referencedAttachmentIds).toEqual(["att-1"]);

    // 5. 点击已清理 #2 芯片不会打开灯箱
    await user.click(assistantChips[1] as HTMLElement);
    expect(screen.queryByRole("dialog")).toBeNull();
  });

  it("长会话加载超过 64 张活跃图片不会淘汰缺失态记录，且 get_attachment_data 失败会收敛至可重试错误态", async () => {
    const user = userEvent.setup({ delay: null });
    const missingAtt = makeAttachment({ id: "att-missing", seqNo: 1, filename: "old-gone.png" });
    const failingAtt = makeAttachment({ id: "att-fail", seqNo: 2, filename: "flaky.png" });
    const activeAtts = Array.from({ length: 65 }, (_, idx) =>
      makeAttachment({ id: `att-act-${idx}`, seqNo: idx + 3, filename: `img-${idx}.png` }),
    );
    const attachmentData: Record<string, AttachmentDataDto> = {};
    for (const att of activeAtts) {
      attachmentData[att.id] = { status: "active", dataUrl: SAMPLE_DATA_URL };
    }
    installMockTauri({ attachmentData });

    const internals = (window as TauriTestWindow).__TAURI_INTERNALS__;
    let failCount = 0;
    const origInvoke = internals?.invoke;
    if (internals && origInvoke) {
      internals.invoke = async (cmd, args = {}) => {
        if (cmd === "get_attachment_data") {
          const id = (args.input as { attachmentId?: string } | undefined)?.attachmentId;
          if (id === "att-fail") {
            failCount += 1;
            if (failCount === 1) throw new Error("IPC transient error");
            return { status: "active", dataUrl: SAMPLE_DATA_URL };
          }
        }
        return origInvoke(cmd, args);
      };
    }

    render(
      <StatefulWorkspace
        initialMessages={[
          { id: "u1", role: "user", content: "长会话图集", createdAtMs: 1, attachments: [missingAtt, failingAtt, ...activeAtts] },
        ]}
      />,
    );

    expect(await screen.findByText("#1 old-gone.png · 已清理或缺失")).toBeInTheDocument();
    expect(await screen.findByText("flaky.png · 加载失败")).toBeInTheDocument();

    // 打开失败项灯箱时会自动重试并成功加载图片
    await user.click(screen.getByRole("button", { name: "查看图片 #2 flaky.png" }));
    const dialog = await screen.findByRole("dialog");
    expect(await within(dialog).findByRole("img", { name: "flaky.png" })).toHaveAttribute("src", SAMPLE_DATA_URL);
  });

  it("支持 @/# 浮层键盘 ArrowDown/Enter 选中第 2 项、Escape 关闭后不因 keyup 重弹，并隔离非视觉模型拦截", async () => {
    const user = userEvent.setup({ delay: null });
    const att1 = makeAttachment({ id: "att-1", seqNo: 1, filename: "chart.png" });
    const att2 = makeAttachment({ id: "att-2", seqNo: 2, filename: "second.png" });
    installMockTauri({
      attachmentData: {
        "att-1": { status: "active", dataUrl: SAMPLE_DATA_URL },
        "att-2": { status: "active", dataUrl: SAMPLE_DATA_URL },
      },
    });

    const noVisionStatus: RuntimeStatusDto = {
      ...readyStatus,
      profiles: readyStatus.profiles.map((p) =>
        p.id === "ant-main"
          ? { ...p, resolvedModels: { "claude-sonnet-4-5": { contextWindow: 200_000, supportsVision: false } } }
          : p,
      ),
    };

    const onSend = vi.fn();
    const drafts: ComposerDraft[] = [];
    render(
      <StatefulWorkspace
        initialMessages={[{ id: "u1", role: "user", content: "看图", createdAtMs: 1, attachments: [att1, att2] }]}
        runtimeStatus={noVisionStatus}
        onSend={onSend}
        onDraftRecord={(d) => drafts.push(d)}
      />,
    );

    const textarea = screen.getByRole("textbox", { name: "输入消息" });
    // 手打自由正文 "修复 PR #1" 后按真实键盘 Escape 关闭浮层，keyup 后必须保持关闭且不误收集 referencedAttachmentIds
    await user.type(textarea, "修复 PR #1");
    expect(screen.getByRole("listbox", { name: "引用图片" })).toBeInTheDocument();
    await user.keyboard("{Escape}");
    expect(screen.queryByRole("listbox", { name: "引用图片" })).toBeNull();
    expect(drafts.at(-1)?.referencedAttachmentIds).toBeUndefined();
    expect(screen.queryByText(/当前模型不支持图片输入/)).toBeNull();
    expect(screen.getByRole("button", { name: "发送" })).toBeEnabled();

    // 清空后键入 @ 打开浮层，按真实键盘 {ArrowDown}{Enter} 必须选中第 2 项（#2）并收集 att-2 且触发非视觉拦截
    await user.clear(textarea);
    await user.type(textarea, "@");
    const listbox = await screen.findByRole("listbox", { name: "引用图片" });
    expect(within(listbox).getAllByRole("option")).toHaveLength(2);
    await user.keyboard("{ArrowDown}{Enter}");
    expect(screen.queryByRole("listbox", { name: "引用图片" })).toBeNull();
    expect(drafts.at(-1)?.text).toBe("#2 ");
    expect(drafts.at(-1)?.referencedAttachmentIds).toEqual(["att-2"]);
    expect(screen.getByText(/当前模型不支持图片输入/)).toBeInTheDocument();
    expect(screen.getByRole("button", { name: "发送" })).toBeDisabled();
  });

  it("图片报错按会话隔离且发送后清理，且进出斜杠命令态不丢弃已挂载待发图片", async () => {
    const user = userEvent.setup({ delay: null });
    installMockTauri({
      pickedImages: [
        {
          files: [],
          rejectedCount: 1,
          errors: ["文件超过 5 MiB 上限"],
        },
      ],
    });
    const onSend = vi.fn();
    const { rerender } = render(
      <StatefulWorkspace
        sessionKey="sess-a"
        initialMessages={[{ id: "u1", role: "user", content: "历史消息", createdAtMs: 1 }]}
        initialDraft={{ commandId: null, text: "", attachments: [makePending(1)] }}
        onSend={onSend}
      />,
    );

    // 1. 进入 /compact 命令态再退出，原待发图片仍完整保留
    const textarea = screen.getByRole("textbox", { name: "输入消息" });
    await user.type(textarea, "/compact ");
    expect(screen.getByRole("button", { name: "退出命令" })).toBeInTheDocument();
    await user.click(screen.getByRole("button", { name: "退出命令" }));
    expect(screen.getByRole("button", { name: "插入图片 #1 shot-1.png" })).toBeInTheDocument();

    // 2. 触发选图错误后，切换到 sess-b 不应残留 sess-a 的错误条
    await user.click(screen.getByRole("button", { name: "添加图片" }));
    expect(await screen.findByText("文件超过 5 MiB 上限")).toBeInTheDocument();
    rerender(
      <StatefulWorkspace
        sessionKey="sess-b"
        initialMessages={[{ id: "u1", role: "user", content: "历史消息", createdAtMs: 1 }]}
        initialDraft={{ commandId: null, text: "", attachments: [makePending(1)] }}
        onSend={onSend}
      />,
    );
    expect(screen.queryByText("文件超过 5 MiB 上限")).toBeNull();

    // 3. 切回 sess-a 后发送消息，错误条随提交立即清空
    rerender(
      <StatefulWorkspace
        sessionKey="sess-a"
        initialMessages={[{ id: "u1", role: "user", content: "历史消息", createdAtMs: 1 }]}
        initialDraft={{ commandId: null, text: "", attachments: [makePending(1)] }}
        onSend={onSend}
      />,
    );
    expect(screen.getByText("文件超过 5 MiB 上限")).toBeInTheDocument();
    await user.click(screen.getByRole("button", { name: "发送" }));
    expect(onSend).toHaveBeenCalledOnce();
    expect(screen.queryByText("文件超过 5 MiB 上限")).toBeNull();
  });

  it("支持按钮 pickImageFiles 与桌面原生 drag-drop + readImageFiles 入队、#N 快捷插入与删除重排", async () => {
    const user = userEvent.setup({ delay: null });
    const mock = installMockTauri({
      pickedImages: [
        {
          files: [{ filename: "a.png", mediaType: "image/png", width: 200, height: 100, byteSize: 512, base64Data: SAMPLE_PNG_B64 }],
          rejectedCount: 0,
        },
      ],
      readImages: [
        {
          files: [{ filename: "b.png", mediaType: "image/png", width: 300, height: 200, byteSize: 600, base64Data: SAMPLE_PNG_B64 }],
          rejectedCount: 0,
        },
      ],
    });
    const drafts: ComposerDraft[] = [];
    const onSend = vi.fn();
    render(
      <StatefulWorkspace
        initialMessages={[{ id: "u1", role: "user", content: "先发一张", createdAtMs: 1, attachments: [makeAttachment({ seqNo: 1 })] }]}
        onSend={onSend}
        onDraftRecord={(d) => drafts.push(d)}
      />,
    );

    // 1. 点击“添加图片”按钮触发 pick_image_files 并按 max(seqNo)+1 预测为 #2
    await user.click(screen.getByRole("button", { name: "添加图片" }));
    expect(await screen.findByRole("button", { name: "插入图片 #2 a.png" })).toBeInTheDocument();
    expect(screen.getByRole("button", { name: "发送" })).toBeEnabled();

    // 2. 通过原生 tauri://drag-* + read_image_files 推送拖放图片，续编为 #3
    await waitFor(() => expect(mock.calls.filter((c) => c === "plugin:event|listen")).toHaveLength(4));
    mock.emitDragDrop("tauri://drag-enter", { paths: ["C:\\drop\\b.png"], position: { x: 0, y: 0 } });
    mock.emitDragDrop("tauri://drag-drop", { paths: ["C:\\drop\\b.png"], position: { x: 0, y: 0 } });
    await waitFor(() => expect(mock.calls).toContain("read_image_files"));
    expect(await screen.findByRole("button", { name: "插入图片 #3 b.png" })).toBeInTheDocument();

    // 3. 点击缩略图快捷插入 #2，删除 #2 后原 #3 自动重排为 #2
    await user.click(screen.getByRole("button", { name: "插入图片 #2 a.png" }));
    expect(drafts.at(-1)?.text).toContain("#2 ");
    await user.click(screen.getByRole("button", { name: "移除图片 #2" }));
    expect(await screen.findByRole("button", { name: "插入图片 #2 b.png" })).toBeInTheDocument();
  });
});
