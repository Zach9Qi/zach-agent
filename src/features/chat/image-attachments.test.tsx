import { fireEvent, render, screen, waitFor, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { useState } from "react";
import { afterEach, describe, expect, it, vi } from "vitest";

import type { PickedImageFilesDto, SessionAttachmentDto } from "@/types/ipc-chat";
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
    sha256: "a".repeat(64),
    mediaType: "image/png",
    byteSize: 2048,
    width: 1200,
    height: 800,
    ...overrides,
  };
}

function makePending(idx: number): PendingImageAttachment {
  return {
    id: `p-${idx}`,
    source: "inline",
    mediaType: "image/png",
    base64Data: SAMPLE_PNG_B64,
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

  it("单图不贴角标、多图显 1/2 角标与图片不可用占位，#N 按普通文本渲染，attachment:// 直连打开极简 Dialog 灯箱", async () => {
    const user = userEvent.setup({ delay: null });
    const attSolo = makeAttachment({ sha256: "1".repeat(64) });
    const att1 = makeAttachment({ sha256: "2".repeat(64) });
    const att2 = makeAttachment({ sha256: "" });
    const mock = installMockTauri();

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

    // 1. 单图气泡不贴角标，多图纯图气泡无空 <p> 且展示局部角标 1/2 与不可用占位
    const viewButtons = await screen.findAllByRole("button", { name: "查看图 1" });
    expect(viewButtons).toHaveLength(2);
    const soloButton = viewButtons[0] as HTMLElement;
    const multiFirstButton = viewButtons[1] as HTMLElement;
    expect(within(soloButton).queryByText("1")).toBeNull();
    expect(within(multiFirstButton).getByText("1")).toBeInTheDocument();
    expect(multiFirstButton.parentElement?.parentElement?.querySelector("p")).toBeNull();

    const soloImg = within(soloButton).getByRole("img", { name: "图 1" });
    expect(soloImg).toHaveAttribute("src", `http://attachment.localhost/${"1".repeat(64)}.png`);
    expect(soloImg).toHaveAttribute("loading", "lazy");

    const unavailableTile = await screen.findByRole("img", { name: "图 2（图片不可用）" });
    expect(within(unavailableTile).getByText("2")).toBeInTheDocument();
    expect(within(unavailableTile).getByText("图片不可用")).toBeInTheDocument();

    // 2. 用户正文与助手 Markdown 中的 #1/#2 按普通文本渲染，不转芯片按钮
    const article = screen.getByRole("article");
    expect(within(article).queryAllByRole("button")).toEqual([]);
    expect(screen.getByText("结合 #1 和 #2 分析").querySelector("button")).toBeNull();

    // 3. 点击活跃多图第 1 张打开极简 Dialog 灯箱：无文件名、无尺寸/体积副标题、无“引用 #N”按钮，且不触发 get_attachment_data IPC
    await user.click(multiFirstButton);
    const dialog = await screen.findByRole("dialog");
    expect(within(dialog).getByRole("heading", { name: "图 1" })).toBeInTheDocument();
    expect(within(dialog).queryByText(/1200 × 800|2 KB/)).toBeNull();
    expect(within(dialog).queryByRole("button", { name: /引用/ })).toBeNull();
    expect(within(dialog).getByRole("img", { name: "图 1" })).toHaveAttribute(
      "src",
      `http://attachment.localhost/${"2".repeat(64)}.png`,
    );
    expect(mock.calls).not.toContain("get_attachment_data");

    expect(within(dialog).queryByRole("button", { name: "关闭" })).toBeNull();
    await user.click(within(dialog).getByRole("button", { name: "关闭对话框" }));
    expect(screen.queryByRole("dialog")).toBeNull();

    // 4. 点击不可用占位不会打开灯箱
    await user.click(unavailableTile);
    expect(screen.queryByRole("dialog")).toBeNull();
  });

  it("长会话加载超过 64 张活跃图片全部经 attachment:// 并发直连且无 64 槽淘汰，404 触发 onError 降级占位", async () => {
    const user = userEvent.setup({ delay: null });
    const legacyUnavailable = makeAttachment({ sha256: "" });
    const flakyAtt = makeAttachment({ sha256: "f".repeat(64) });
    const activeAtts = Array.from({ length: 65 }, (_, idx) =>
      makeAttachment({ sha256: (idx + 1).toString(16).padStart(2, "0").repeat(32) }),
    );
    const mock = installMockTauri();

    render(
      <StatefulWorkspace
        initialMessages={[
          {
            id: "u1",
            role: "user",
            content: "长会话图集",
            createdAtMs: 1,
            attachments: [legacyUnavailable, flakyAtt, ...activeAtts],
          },
        ]}
      />,
    );

    expect(await screen.findByRole("img", { name: "图 1（图片不可用）" })).toHaveTextContent("图片不可用");
    const activeImgButtons = await screen.findAllByRole("button", { name: /^查看图 \d+$/ });
    expect(activeImgButtons).toHaveLength(66);

    const flakyImg = screen.getByRole("img", { name: "图 2" });
    expect(flakyImg).toHaveAttribute("src", `http://attachment.localhost/${"f".repeat(64)}.png`);
    fireEvent.error(flakyImg);
    expect(screen.getByRole("img", { name: "图 2（图片不可用）" })).toHaveTextContent("图片不可用");

    await user.click(screen.getByRole("button", { name: "查看图 3" }));
    const dialog = await screen.findByRole("dialog");
    expect(within(dialog).getByRole("img", { name: "图 3" })).toHaveAttribute(
      "src",
      `http://attachment.localhost/${activeAtts[0]?.sha256}.png`,
    );
    expect(mock.calls).not.toContain("get_attachment_data");
  });

  it("键入 @ 或 #1 不弹出历史选图菜单，且非视觉模型仅拦截含待发送图片的草稿", async () => {
    const user = userEvent.setup({ delay: null });
    const att1 = makeAttachment({ sha256: "4".repeat(64) });
    installMockTauri();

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
    const shaPick = "1".repeat(64);
    const shaDrop1 = "2".repeat(64);
    const shaDrop2 = "3".repeat(64);
    const mock = installMockTauri({
      pickedImages: [{ files: [{ sha256: shaPick, mediaType: "image/png", width: 200, height: 100, byteSize: 512 }], rejectedCount: 0 }],
      readImages: [
        { files: [{ sha256: shaDrop1, mediaType: "image/png", width: 300, height: 200, byteSize: 600 }], rejectedCount: 0 },
        { files: [{ sha256: shaDrop2, mediaType: "image/png", width: 300, height: 200, byteSize: 600 }], rejectedCount: 0 },
      ],
    });
    const drafts: ComposerDraft[] = [];
    const onSend = vi.fn();
    render(
      <StatefulWorkspace
        initialMessages={[{ id: "u1", role: "user", content: "先发一张", createdAtMs: 1, attachments: [makeAttachment()] }]}
        onSend={onSend}
        onDraftRecord={(d) => drafts.push(d)}
      />,
    );

    // 1. 点击“添加图片”按钮触发 pick_image_files，桌面预暂存图直接使用 attachmentUrl(sha256) 展示方图且不展示文件名
    await user.click(screen.getByRole("button", { name: "添加图片" }));
    const firstCard = await screen.findByRole("button", { name: "插入图 1" });
    expect(within(firstCard).getByText("1")).toBeInTheDocument();
    expect(within(firstCard).getByRole("img", { name: "图 1" })).toHaveAttribute(
      "src",
      `http://attachment.localhost/${shaPick}.png`,
    );
    expect(screen.queryByText("a.png")).toBeNull();
    expect(screen.getByRole("button", { name: "发送" })).toBeEnabled();

    // 2. 通过原生 tauri://drag-* + read_image_files 推送拖放图片，局部角标顺排为 2 且同样直连 attachmentUrl
    await waitFor(() => expect(mock.calls.filter((c) => c === "plugin:event|listen")).toHaveLength(4));
    mock.emitDragDrop("tauri://drag-enter", { paths: ["C:\\drop\\b.png"], position: { x: 0, y: 0 } });
    mock.emitDragDrop("tauri://drag-drop", { paths: ["C:\\drop\\b.png"], position: { x: 0, y: 0 } });
    await waitFor(() => expect(mock.calls).toContain("read_image_files"));
    const secondCard = await screen.findByRole("button", { name: "插入图 2" });
    expect(within(secondCard).getByText("2")).toBeInTheDocument();
    expect(within(secondCard).getByRole("img", { name: "图 2" })).toHaveAttribute(
      "src",
      `http://attachment.localhost/${shaDrop1}.png`,
    );
    expect(screen.queryByText("b.png")).toBeNull();

    // 3. 点击 × 移除第 2 张不冒泡触发插入；点击第 1 张插入图片胶囊（序列化 "图 1 "），移除第 1 张后自动清理对应胶囊并重排剩图
    await user.click(screen.getByRole("button", { name: "移除图 2" }));
    expect(drafts.at(-1)?.text).toBe("");
    expect(screen.queryByRole("button", { name: "插入图 2" })).toBeNull();

    mock.emitDragDrop("tauri://drag-drop", { paths: ["C:\\drop\\c.png"], position: { x: 0, y: 0 } });
    await waitFor(() => expect(mock.calls.filter((c) => c === "read_image_files")).toHaveLength(2));
    await screen.findByRole("button", { name: "插入图 2" });
    await user.click(screen.getByRole("button", { name: "插入图 1" }));
    expect(drafts.at(-1)?.text).toBe("图 1 ");
    const editor = screen.getByRole("textbox", { name: "输入消息" });
    expect(within(editor).getByRole("button", { name: "查看图 1" })).toBeInTheDocument();
    await user.click(screen.getByRole("button", { name: "移除图 1" }));
    expect(drafts.at(-1)?.text).toBe("");
    expect(within(editor).queryByRole("button", { name: "查看图 1" })).toBeNull();
    expect(await screen.findByRole("button", { name: "插入图 1" })).toBeInTheDocument();
  });
});
