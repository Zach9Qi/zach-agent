import { render, screen, waitFor, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { useState } from "react";
import { afterEach, describe, expect, it, vi } from "vitest";

import type {
  AttachmentDataDto,
  ImageDropEventDto,
  PickedImageFilesDto,
  SessionAttachmentDto,
} from "@/types/ipc-chat";
import type { RuntimeStatusDto } from "@/types/ipc-provider";
import type { ChatMessage, PendingImageAttachment } from "@/types/ui-chat";

import {
  buildAttachmentCandidates,
  computeScaledDimensions,
  detectAlphaChannel,
  extractAttachmentMention,
  isActiveModelVisionBlocked,
  MAX_IMAGE_FILE_BYTES,
  MAX_IMAGES_PER_MESSAGE,
  mergePendingAttachments,
  nextAttachmentSeqNo,
  normalizePickedImage,
  pruneRemovedReferencedIds,
  splitImageRefTokens,
  type RasterLoader,
} from "./attachments/image-attachments";
import { ChatWorkspace } from "./ChatWorkspace";
import {
  applyComposerTextChange,
  plainDraft,
  resolveComposerSubmission,
  type ComposerDraft,
} from "./composer/slash-commands";
import {
  appendAcceptedRunMessages,
  upsertAcceptedSessionSummary,
} from "./state/session-helpers";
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

interface TauriTestWindow extends Window {
  isTauri?: boolean;
  __TAURI_INTERNALS__?: {
    invoke: (cmd: string, args?: Record<string, unknown>) => Promise<unknown>;
    transformCallback: (cb?: (payload: ChannelPacket) => void) => number;
    unregisterCallback: (id: number) => void;
    metadata: {
      currentWindow: { label: string };
      currentWebview: { label: string; windowLabel: string };
    };
  };
}

function installMockTauri(options?: {
  attachmentData?: Record<string, AttachmentDataDto>;
  pickedImages?: PickedImageFilesDto[];
}) {
  const calls: string[] = [];
  const callbacks = new Map<number, (packet: ChannelPacket) => void>();
  const pickedQueue = [...(options?.pickedImages ?? [])];
  let nextCbId = 1;
  let dropChannelId: number | null = null;
  let packetIndex = 0;

  const win = window as TauriTestWindow;
  win.isTauri = true;
  win.__TAURI_INTERNALS__ = {
    async invoke(cmd, args = {}) {
      calls.push(cmd);
      if (cmd === "get_attachment_data") {
        const input = args.input as { attachmentId?: string } | undefined;
        return (input?.attachmentId && options?.attachmentData?.[input.attachmentId]) || { status: "missing" };
      }
      if (cmd === "pick_image_files") {
        return pickedQueue.shift() ?? { files: [], rejectedCount: 0 };
      }
      if (cmd === "watch_image_drops") {
        const raw = args.onEvent as { toJSON?: () => string } | string | undefined;
        const token = typeof raw === "string" ? raw : (raw?.toJSON?.() ?? "");
        const match = /^__CHANNEL__:(\d+)$/.exec(token);
        if (match?.[1]) dropChannelId = Number(match[1]);
        return undefined;
      }
      return undefined;
    },
    transformCallback(cb) {
      const id = nextCbId++;
      if (cb) callbacks.set(id, cb);
      return id;
    },
    unregisterCallback(id) {
      callbacks.delete(id);
    },
    metadata: {
      currentWindow: { label: "main" },
      currentWebview: { label: "main", windowLabel: "main" },
    },
  };

  return {
    calls,
    emitImageDrop(event: ImageDropEventDto) {
      if (dropChannelId !== null) {
        callbacks.get(dropChannelId)?.({ index: packetIndex++, message: event });
      }
    },
  };
}

afterEach(() => {
  const win = window as TauriTestWindow;
  delete win.isTauri;
  delete win.__TAURI_INTERNALS__;
});

describe("图片预处理纯函数：Canvas 缩放、Alpha/GIF 保留与 10 张/5 MiB 上限", () => {
  it("最长边 > 2048px 等比缩放，含 Alpha 的 PNG 保留 image/png，无透明 PNG 压缩为 JPEG，GIF 原字节直通", async () => {
    expect(computeScaledDimensions(4096, 2048)).toEqual({ width: 2048, height: 1024, scaled: true });
    expect(computeScaledDimensions(1600, 1200)).toEqual({ width: 1600, height: 1200, scaled: false });
    expect(detectAlphaChannel(new Uint8ClampedArray([255, 0, 0, 255, 0, 255, 0, 128]))).toBe(true);
    expect(detectAlphaChannel(new Uint8ClampedArray([255, 0, 0, 255, 0, 255, 0, 255]))).toBe(false);

    const alphaLoader: RasterLoader = async (_url, targetW, targetH) => ({
      width: targetW,
      height: targetH,
      hasAlpha: () => true,
      exportBase64: (mediaType) => ({ mediaType, base64Data: SAMPLE_PNG_B64 }),
    });
    const alphaRes = await normalizePickedImage(
      { filename: "logo.png", mediaType: "image/png", width: 3000, height: 1500, byteSize: 4000, base64Data: SAMPLE_PNG_B64 },
      alphaLoader,
    );
    expect(alphaRes.ok).toBe(true);
    if (alphaRes.ok) {
      expect(alphaRes.attachment.mediaType).toBe("image/png");
      expect(alphaRes.attachment.width).toBe(2048);
      expect(alphaRes.attachment.height).toBe(1024);
    }

    const exportTypes: string[] = [];
    const opaqueLoader: RasterLoader = async (_url, targetW, targetH) => ({
      width: targetW,
      height: targetH,
      hasAlpha: () => false,
      exportBase64: (mediaType) => {
        exportTypes.push(mediaType);
        return { mediaType, base64Data: SAMPLE_PNG_B64 };
      },
    });
    const opaqueRes = await normalizePickedImage(
      { filename: "photo.png", mediaType: "image/png", width: 4000, height: 3000, byteSize: 4000, base64Data: SAMPLE_PNG_B64 },
      opaqueLoader,
    );
    expect(opaqueRes.ok).toBe(true);
    if (opaqueRes.ok) {
      expect(opaqueRes.attachment.mediaType).toBe("image/jpeg");
      expect(exportTypes).toEqual(["image/jpeg"]);
    }

    const gifLoader = vi.fn();
    const gifRes = await normalizePickedImage(
      { filename: "anim.gif", mediaType: "image/gif", width: 3000, height: 3000, byteSize: 2048, base64Data: "R0lGODlhAQABAIAAAAUEBAAAACwAAAAAAQABAAACAkQBADs=" },
      gifLoader,
    );
    expect(gifRes.ok).toBe(true);
    expect(gifLoader).not.toHaveBeenCalled();

    const hugeGif = await normalizePickedImage({
      filename: "huge.gif",
      mediaType: "image/gif",
      width: 500,
      height: 500,
      byteSize: MAX_IMAGE_FILE_BYTES + 1,
      base64Data: "AAAA",
    });
    expect(hugeGif.ok).toBe(false);

    const existing = Array.from({ length: 8 }, (_, i) => makePending(i + 1));
    const incoming = Array.from({ length: 5 }, (_, i) => makePending(i + 9));
    const merged = mergePendingAttachments(existing, incoming);
    expect(merged.next).toHaveLength(MAX_IMAGES_PER_MESSAGE);
    expect(merged.error).toContain("10");

    // WKWebView（macOS）下 canvas.toDataURL("image/webp") 回退成未压缩 image/png：
    // 非透明 WebP 必须降级尝试 image/jpeg，透明 WebP 必须保留 image/png 不丢 Alpha。
    const hugeBase64 = "A".repeat(Math.ceil(((MAX_IMAGE_FILE_BYTES + 1024) * 4) / 3));
    const webkitOpaqueLoader: RasterLoader = async (_url, targetW, targetH) => ({
      width: targetW,
      height: targetH,
      hasAlpha: () => false,
      exportBase64: (mediaType) =>
        mediaType === "image/webp"
          ? { mediaType: "image/png", base64Data: hugeBase64 }
          : { mediaType: "image/jpeg", base64Data: SAMPLE_PNG_B64 },
    });
    const webkitOpaque = await normalizePickedImage(
      { filename: "big.webp", mediaType: "image/webp", width: 3200, height: 1800, byteSize: 4000, base64Data: SAMPLE_PNG_B64 },
      webkitOpaqueLoader,
    );
    expect(webkitOpaque.ok).toBe(true);
    if (webkitOpaque.ok) expect(webkitOpaque.attachment.mediaType).toBe("image/jpeg");

    const webkitAlphaLoader: RasterLoader = async (_url, targetW, targetH) => ({
      width: targetW,
      height: targetH,
      hasAlpha: () => true,
      exportBase64: (mediaType) =>
        mediaType === "image/webp" ? null : { mediaType: "image/png", base64Data: SAMPLE_PNG_B64 },
    });
    const webkitAlpha = await normalizePickedImage(
      { filename: "alpha.webp", mediaType: "image/webp", width: 3200, height: 1800, byteSize: 4000, base64Data: SAMPLE_PNG_B64 },
      webkitAlphaLoader,
    );
    expect(webkitAlpha.ok).toBe(true);
    if (webkitAlpha.ok) expect(webkitAlpha.attachment.mediaType).toBe("image/png");
  });
});

describe("#N 预测、纯图提交、乐观合并、分词边界与非视觉守卫", () => {
  it("支持纯图提交、#N 续编、乐观气泡附件与标题回退，且按定界精确切分 #N", () => {
    const att1 = makeAttachment({ id: "a1", seqNo: 1, filename: "diagram.png" });
    const att3 = makeAttachment({ id: "a3", seqNo: 3, filename: "error.png" });
    expect(nextAttachmentSeqNo([att1, att3])).toBe(4);

    const imageOnlyDraft: ComposerDraft = { commandId: null, text: "   ", attachments: [makePending(1)] };
    expect(resolveComposerSubmission(imageOnlyDraft)).toEqual({ kind: "message", content: "" });
    expect(applyComposerTextChange(imageOnlyDraft, "对比 #1").attachments).toHaveLength(1);

    const summaries = upsertAcceptedSessionSummary([], {
      ackSessionId: "sess-img",
      content: "",
      approvalMode: "auto_edit",
      attachments: [att1],
      now: 1000,
    });
    expect(summaries[0]?.title).toBe("diagram.png");

    const transcripts = appendAcceptedRunMessages(
      {},
      {
        ackSessionId: "sess-img",
        runId: "run-1",
        content: "",
        userMessageId: "u-1",
        assistantMessageId: "a-1",
        attachments: [att1],
      },
    );
    expect(transcripts["sess-img"]?.messages[0]?.attachments).toEqual([att1]);

    const known = new Set([1, 2]);
    expect(splitImageRefTokens("对比#1和#2，忽略 foo#1、##1、#1a、#99", known)).toEqual([
      { kind: "text", value: "对比" },
      { kind: "ref", seqNo: 1, raw: "#1" },
      { kind: "text", value: "和" },
      { kind: "ref", seqNo: 2, raw: "#2" },
      { kind: "text", value: "，忽略 foo#1、##1、#1a、#99" },
    ]);

    expect(extractAttachmentMention(plainDraft("看 @dia"), 6)).toEqual({ start: 2, end: 6, query: "dia" });
    expect(extractAttachmentMention(plainDraft("user@example.com"), 16)).toBeNull();
    const candidates = buildAttachmentCandidates([att1, att3], [makePending(1)], "", new Set(["a3"]));
    expect(candidates.map((c) => [c.kind, c.seqNo, c.missing])).toEqual([
      ["history", 1, false],
      ["history", 3, true],
      ["pending", 4, false],
    ]);
    expect(pruneRemovedReferencedIds("只保留 #1", ["a1", "a3"], [att1, att3])).toEqual(["a1"]);
  });

  it("非视觉模型（supportsVision === false）拦截新图与可用旧图引用，放行已缺失旧图引用、纯文本追问与未知模型", () => {
    const attActive = makeAttachment({ id: "a1", seqNo: 1 });
    const attMissing = makeAttachment({ id: "a2", seqNo: 2 });
    const noVisionStatus: RuntimeStatusDto = {
      ...readyStatus,
      profiles: readyStatus.profiles.map((p) =>
        p.id === "ant-main"
          ? { ...p, resolvedModels: { "claude-sonnet-4-5": { contextWindow: 200_000, supportsVision: false } } }
          : p,
      ),
    };
    expect(isActiveModelVisionBlocked(noVisionStatus, 1, [], [attActive])).toBe(true);
    expect(isActiveModelVisionBlocked(noVisionStatus, 0, ["a1"], [attActive])).toBe(true);
    expect(isActiveModelVisionBlocked(noVisionStatus, 0, ["a2"], [attActive, attMissing], new Set(["a2"]))).toBe(false);
    expect(isActiveModelVisionBlocked(noVisionStatus, 0, [], [attActive])).toBe(false);
    expect(isActiveModelVisionBlocked(readyStatus, 1, ["a1"], [attActive])).toBe(false);
  });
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
    const userRows = document.querySelectorAll('[data-message-role="user"]');
    expect(userRows[0]?.querySelector("p")).toBeNull();
    expect(await screen.findByText("#2 old.png · 已清理或缺失")).toBeInTheDocument();

    // 2. 助手 Markdown 仅将正文已知 #1/#2 转为芯片，跳过 inline code、pre 与 a，且忽略未知 #9
    const assistantChips = document.querySelectorAll('[data-image-ref-container="assistant"]');
    expect(assistantChips).toHaveLength(2);
    expect(assistantChips[0]?.textContent).toBe("#1");
    expect(assistantChips[1]?.textContent).toBe("#2");
    expect(document.querySelector("code")?.querySelector("button")).toBeNull();
    expect(document.querySelector("pre")?.querySelector("button")).toBeNull();
    expect(document.querySelector("a")?.querySelector("button")).toBeNull();

    // 3. 双向悬停高亮：悬停助手 #1 芯片同步高亮用户气泡缩略图与用户正文 #1 芯片
    await user.hover(assistantChips[0] as HTMLElement);
    expect(document.querySelector('[data-attachment-seq="1"]')).toHaveAttribute("data-attachment-highlighted", "true");
    expect(document.querySelector('[data-image-ref-container="user"][data-image-ref-chip="1"]')).toHaveAttribute(
      "data-image-ref-active",
      "true",
    );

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

  it("支持按钮 pickImageFiles 与桌面 watchImageDrops 通道入队、#N 快捷插入与删除重排", async () => {
    const user = userEvent.setup({ delay: null });
    const mock = installMockTauri({
      pickedImages: [
        {
          files: [
            { filename: "a.png", mediaType: "image/png", width: 200, height: 100, byteSize: 512, base64Data: SAMPLE_PNG_B64 },
          ],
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

    // 2. 通过 watch_image_drops Channel 推送拖放图片，续编为 #3
    await waitFor(() => expect(mock.calls).toContain("watch_image_drops"));
    mock.emitImageDrop({ kind: "enter" });
    mock.emitImageDrop({
      kind: "drop",
      files: [
        { filename: "b.png", mediaType: "image/png", width: 300, height: 200, byteSize: 600, base64Data: SAMPLE_PNG_B64 },
      ],
      rejectedCount: 0,
    });
    expect(await screen.findByRole("button", { name: "插入图片 #3 b.png" })).toBeInTheDocument();

    // 3. 点击缩略图快捷插入 #2，删除 #2 后原 #3 自动重排为 #2
    await user.click(screen.getByRole("button", { name: "插入图片 #2 a.png" }));
    expect(drafts.at(-1)?.text).toContain("#2 ");
    await user.click(screen.getByRole("button", { name: "移除图片 #2" }));
    expect(await screen.findByRole("button", { name: "插入图片 #2 b.png" })).toBeInTheDocument();
  });
});
