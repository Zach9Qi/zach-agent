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

describe("ChatWorkspace 多模态交互：极简缩略图、局部角标、极简灯箱与去跨轮引用", () => {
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

  it("单图不贴角标、多图显 1/2 角标与缺失占位，#N 按普通文本渲染，点击打开极简 Dialog 灯箱", async () => {
    const user = userEvent.setup({ delay: null });
    const attSolo = makeAttachment({ id: "att-solo", seqNo: 1, filename: "solo.png" });
    const att1 = makeAttachment({ id: "att-1", seqNo: 2, filename: "ui.png" });
    const att2 = makeAttachment({ id: "att-2", seqNo: 3, filename: "old.png" });
    const mock = installMockTauri({
      attachmentData: {
        "att-solo": { status: "active", dataUrl: SAMPLE_DATA_URL },
        "att-1": { status: "active", dataUrl: SAMPLE_DATA_URL },
      },
    });

    const messages: ChatMessage[] = [
      { id: "u0", role: "user", content: "单图说明", createdAtMs: 1, attachments: [attSolo] },
      { id: "u1", role: "user", content: "", createdAtMs: 2, attachments: [att1, att2] },
      { id: "u2", role: "user", content: "结合 #1 和 #2 分析", createdAtMs: 3 },
      {
        id: "a1",
        role: "assistant",
        content: "请看 #1 与已清理的 #2，不应渲染为引用按钮。",
        status: "completed",
        createdAtMs: 4,
      },
    ];

    render(<StatefulWorkspace initialMessages={messages} />);

    // 1. 单图气泡不贴角标，多图纯图气泡无空 <p> 且展示局部角标 1/2 与缺失占位，不暴露 filename
    const viewButtons = await screen.findAllByRole("button", { name: "查看图 1" });
    expect(viewButtons).toHaveLength(2);
    const soloButton = viewButtons[0] as HTMLElement;
    const multiFirstButton = viewButtons[1] as HTMLElement;
    expect(within(soloButton).queryByText("1")).toBeNull();
    expect(within(multiFirstButton).getByText("1")).toBeInTheDocument();
    expect(multiFirstButton.parentElement?.parentElement?.querySelector("p")).toBeNull();

    const missingTile = await screen.findByRole("img", { name: "图 2（已清理或缺失）" });
    expect(within(missingTile).getByText("2")).toBeInTheDocument();
    expect(screen.queryByText(/ui\.png|old\.png|solo\.png/)).toBeNull();

    // 2. 用户正文与助手 Markdown 中的 #1/#2 按普通文本渲染，不转芯片按钮
    const article = screen.getByRole("article");
    expect(within(article).queryAllByRole("button")).toEqual([]);
    expect(screen.getByText("结合 #1 和 #2 分析").querySelector("button")).toBeNull();

    // 3. 点击活跃多图第 1 张打开极简 Dialog 灯箱：无文件名、无尺寸/体积副标题、无“引用 #N”按钮，且复用缓存不重复 IPC
    const callsBeforeOpen = mock.calls.filter((cmd) => cmd === "get_attachment_data").length;
    await user.click(multiFirstButton);
    const dialog = await screen.findByRole("dialog");
    expect(within(dialog).getByRole("heading", { name: "图 1" })).toBeInTheDocument();
    expect(within(dialog).queryByText(/ui\.png|1200 × 800|2 KB/)).toBeNull();
    expect(within(dialog).queryByRole("button", { name: /引用/ })).toBeNull();
    await waitFor(() => {
      expect(within(dialog).getByRole("img", { name: "图 1" })).toHaveAttribute("src", SAMPLE_DATA_URL);
    });
    expect(mock.calls.filter((cmd) => cmd === "get_attachment_data")).toHaveLength(callsBeforeOpen);

    await user.click(within(dialog).getByRole("button", { name: "关闭" }));
    expect(screen.queryByRole("dialog")).toBeNull();

    // 4. 点击已清理占位不会打开灯箱
    await user.click(missingTile);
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

    expect(await screen.findByRole("img", { name: "图 1（已清理或缺失）" })).toBeInTheDocument();
    const failingBtn = await screen.findByTitle("图 2 · 加载失败");
    expect(failingBtn).toHaveAccessibleName("查看图 2");

    // 打开失败项灯箱时会自动重试并成功加载图片
    await user.click(failingBtn);
    const dialog = await screen.findByRole("dialog");
    expect(await within(dialog).findByRole("img", { name: "图 2" })).toHaveAttribute("src", SAMPLE_DATA_URL);
  });

  it("键入 @ 或 #1 不弹出历史选图菜单，且非视觉模型仅拦截含待发送图片的草稿", async () => {
    const user = userEvent.setup({ delay: null });
    const att1 = makeAttachment({ id: "att-1", seqNo: 1, filename: "chart.png" });
    installMockTauri({
      attachmentData: {
        "att-1": { status: "active", dataUrl: SAMPLE_DATA_URL },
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
    const { rerender } = render(
      <StatefulWorkspace
        initialMessages={[{ id: "u1", role: "user", content: "看图", createdAtMs: 1, attachments: [att1] }]}
        runtimeStatus={noVisionStatus}
        onSend={onSend}
      />,
    );

    const textarea = screen.getByRole("textbox", { name: "输入消息" });
    await user.type(textarea, "@图1 #1");
    expect(screen.queryByRole("listbox")).toBeNull();
    expect(screen.queryByText(/当前模型不支持图片输入/)).toBeNull();
    expect(screen.getByRole("button", { name: "发送" })).toBeEnabled();

    rerender(
      <StatefulWorkspace
        key="sess-pending-novision"
        sessionKey="sess-pending-novision"
        initialMessages={[{ id: "u1", role: "user", content: "看图", createdAtMs: 1, attachments: [att1] }]}
        initialDraft={{ commandId: null, text: "", attachments: [makePending(1)] }}
        runtimeStatus={noVisionStatus}
        onSend={onSend}
      />,
    );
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
    expect(screen.getByRole("button", { name: "插入图 1" })).toBeInTheDocument();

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

  it("支持按钮 pickImageFiles 与桌面原生 drag-drop + readImageFiles 入队、紧凑方图插入「图 N 」与点 × 不冒泡", async () => {
    const user = userEvent.setup({ delay: null });
    const mock = installMockTauri({
      pickedImages: [{ files: [{ filename: "a.png", mediaType: "image/png", width: 200, height: 100, byteSize: 512, base64Data: SAMPLE_PNG_B64 }], rejectedCount: 0 }],
      readImages: [
        { files: [{ filename: "b.png", mediaType: "image/png", width: 300, height: 200, byteSize: 600, base64Data: SAMPLE_PNG_B64 }], rejectedCount: 0 },
        { files: [{ filename: "c.png", mediaType: "image/png", width: 300, height: 200, byteSize: 600, base64Data: SAMPLE_PNG_B64 }], rejectedCount: 0 },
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

    // 1. 点击“添加图片”按钮触发 pick_image_files，局部角标从 1 开始且不展示文件名
    await user.click(screen.getByRole("button", { name: "添加图片" }));
    const firstCard = await screen.findByRole("button", { name: "插入图 1" });
    expect(within(firstCard).getByText("1")).toBeInTheDocument();
    expect(screen.queryByText("a.png")).toBeNull();
    expect(screen.getByRole("button", { name: "发送" })).toBeEnabled();

    // 2. 通过原生 tauri://drag-* + read_image_files 推送拖放图片，局部角标顺排为 2
    await waitFor(() => expect(mock.calls.filter((c) => c === "plugin:event|listen")).toHaveLength(4));
    mock.emitDragDrop("tauri://drag-enter", { paths: ["C:\\drop\\b.png"], position: { x: 0, y: 0 } });
    mock.emitDragDrop("tauri://drag-drop", { paths: ["C:\\drop\\b.png"], position: { x: 0, y: 0 } });
    await waitFor(() => expect(mock.calls).toContain("read_image_files"));
    const secondCard = await screen.findByRole("button", { name: "插入图 2" });
    expect(within(secondCard).getByText("2")).toBeInTheDocument();
    expect(screen.queryByText("b.png")).toBeNull();

    // 3. 点击 × 移除第 2 张不冒泡触发插入；点击第 1 张插入 "图 1 "，移除第 1 张后原第 2 张重排为 1
    await user.click(screen.getByRole("button", { name: "移除图 2" }));
    expect(drafts.at(-1)?.text).toBe("");
    expect(screen.queryByRole("button", { name: "插入图 2" })).toBeNull();

    mock.emitDragDrop("tauri://drag-drop", { paths: ["C:\\drop\\c.png"], position: { x: 0, y: 0 } });
    await waitFor(() => expect(mock.calls.filter((c) => c === "read_image_files")).toHaveLength(2));
    await screen.findByRole("button", { name: "插入图 2" });
    await user.click(screen.getByRole("button", { name: "插入图 1" }));
    expect(drafts.at(-1)?.text).toBe("图 1 ");
    await user.click(screen.getByRole("button", { name: "移除图 1" }));
    expect(drafts.at(-1)?.text).toBe("图 1 ");
    expect(await screen.findByRole("button", { name: "插入图 1" })).toBeInTheDocument();
  });
});
