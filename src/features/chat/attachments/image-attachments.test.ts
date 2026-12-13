import { describe, expect, it, vi } from "vitest";

import type { SessionAttachmentDto } from "@/types/ipc-chat";
import type { RuntimeStatusDto } from "@/types/ipc-provider";
import type { PendingImageAttachment } from "@/types/ui-chat";

import {
  applyComposerTextChange,
  plainDraft,
  resolveComposerSubmission,
  type ComposerDraft,
} from "../composer/slash-commands";
import {
  appendAcceptedRunMessages,
  upsertAcceptedSessionSummary,
} from "../state/session-helpers";
import { readyStatus } from "../tests/chat-workspace-fixtures.test.helper";
import {
  alignFilenameExtension,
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
} from "./image-attachments";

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
      expect(opaqueRes.attachment.filename).toBe("photo.jpg");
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
    if (webkitOpaque.ok) {
      expect(webkitOpaque.attachment.mediaType).toBe("image/jpeg");
      expect(webkitOpaque.attachment.filename).toBe("big.jpg");
    }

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
    if (webkitAlpha.ok) {
      expect(webkitAlpha.attachment.mediaType).toBe("image/png");
      expect(webkitAlpha.attachment.filename).toBe("alpha.png");
    }

    expect(alignFilenameExtension("shot.JPEG", "image/jpeg")).toBe("shot.JPEG");
    expect(alignFilenameExtension("clipboard", "image/jpeg")).toBe("clipboard");
    expect(alignFilenameExtension("shot.v2", "image/jpeg")).toBe("shot.v2.jpg");
    expect(alignFilenameExtension("shot.", "image/jpeg")).toBe("shot.jpg");
  });

  it("默认浏览器光栅器按解码后的 naturalWidth/naturalHeight 缩放，避免 EXIF 竖拍照片按 SOF 宽高被拉伸", async () => {
    const drawCalls: Array<{ w: number; h: number; canvasW: number; canvasH: number }> = [];
    const origImage = globalThis.Image;
    const origCreateElement = document.createElement.bind(document);

    class FakeImage {
      naturalWidth = 3024;
      naturalHeight = 4032;
      width = 3024;
      height = 4032;
      onload: (() => void) | null = null;
      onerror: (() => void) | null = null;
      set src(_val: string) {
        queueMicrotask(() => this.onload?.());
      }
    }

    vi.stubGlobal("Image", FakeImage);
    const createSpy = vi.spyOn(document, "createElement").mockImplementation(((tagName: string) => {
      if (tagName !== "canvas") return origCreateElement(tagName);
      const canvas = {
        width: 0,
        height: 0,
        getContext: () => ({
          drawImage: (_img: unknown, _x: number, _y: number, w: number, h: number) => {
            drawCalls.push({ w, h, canvasW: canvas.width, canvasH: canvas.height });
          },
          getImageData: (_x: number, _y: number, w: number, h: number) => ({
            data: new Uint8ClampedArray(w * h * 4).fill(255),
          }),
        }),
        toDataURL: (mediaType: string) => `data:${mediaType};base64,${SAMPLE_PNG_B64}`,
      };
      return canvas as unknown as HTMLCanvasElement;
    }) as typeof document.createElement);

    try {
      const res = await normalizePickedImage({
        filename: "portrait.jpg",
        mediaType: "image/jpeg",
        width: 4032,
        height: 3024,
        byteSize: 2_000_000,
        base64Data: SAMPLE_PNG_B64,
      });
      expect(res.ok).toBe(true);
      if (res.ok) {
        expect(res.attachment.width).toBe(1536);
        expect(res.attachment.height).toBe(2048);
        expect(res.attachment.filename).toBe("portrait.jpg");
      }
      expect(drawCalls).toEqual([{ w: 1536, h: 2048, canvasW: 1536, canvasH: 2048 }]);
    } finally {
      createSpy.mockRestore();
      vi.stubGlobal("Image", origImage);
    }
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
