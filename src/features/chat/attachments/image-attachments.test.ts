import { describe, expect, it } from "vitest";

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
  insertPendingImageRef,
  isActiveModelVisionBlocked,
  MAX_IMAGES_PER_MESSAGE,
  MAX_USER_IMAGE_BYTES,
  mergePendingAttachments,
  normalizeBrowserFile,
  normalizePickedImage,
} from "./image-attachments";

const SAMPLE_SHA256 = "a".repeat(64);
const SAMPLE_PNG_B64 =
  "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAQAAAC1HAwCAAAAC0lEQVR42mP8/x8AAwMCAO+X2dIAAAAASUVORK5CYII=";
const SAMPLE_DATA_URL = `data:image/png;base64,${SAMPLE_PNG_B64}`;

function makeAttachment(overrides?: Partial<SessionAttachmentDto>): SessionAttachmentDto {
  return {
    sha256: SAMPLE_SHA256,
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

describe("图片前端极简预检：零 Canvas 重编直通 BlobRef 与粘贴 Inline 20 MiB 校验", () => {
  it("桌面选图/拖放直接产出于 sha256 引用的 blob_ref，不缩放裁切也不传回 Base64", () => {
    const tallPng = normalizePickedImage({
      sha256: "b".repeat(64),
      mediaType: "image/png",
      width: 1080,
      height: 10000,
      byteSize: 2 * 1024 * 1024,
    });
    expect(tallPng).toEqual({
      ok: true,
      attachment: expect.objectContaining({
        source: "blob_ref",
        sha256: "b".repeat(64),
        mediaType: "image/png",
        width: 1080,
        height: 10000,
        byteSize: 2 * 1024 * 1024,
      }),
    });

    const near20MiB = normalizePickedImage({
      sha256: "c".repeat(64),
      mediaType: "image/gif",
      width: 3000,
      height: 3000,
      byteSize: MAX_USER_IMAGE_BYTES,
    });
    expect(near20MiB.ok).toBe(true);

    expect(
      normalizePickedImage({
        sha256: "d".repeat(64),
        mediaType: "image/png",
        width: 500,
        height: 500,
        byteSize: MAX_USER_IMAGE_BYTES + 1,
      }).ok,
    ).toBe(false);
    expect(
      normalizePickedImage({
        sha256: "bad-hash",
        mediaType: "image/png",
        width: 100,
        height: 100,
        byteSize: 128,
      }).ok,
    ).toBe(false);
    expect(
      normalizePickedImage({
        sha256: SAMPLE_SHA256,
        mediaType: "image/svg+xml",
        width: 100,
        height: 100,
        byteSize: 128,
      }).ok,
    ).toBe(false);

    const existing = Array.from({ length: 8 }, (_, i) => makePending(i + 1));
    const incoming = Array.from({ length: 5 }, (_, i) => makePending(i + 9));
    const merged = mergePendingAttachments(existing, incoming);
    expect(merged.next).toHaveLength(MAX_IMAGES_PER_MESSAGE);
    expect(merged.error).toContain("10");
  });

  it("剪贴板粘贴/网页文件按 20 MiB 上限读取原图 Base64 本地预览，零 Canvas 介入且拒收超限图", async () => {
    const okFile = new File([Uint8Array.from([0x89, 0x50, 0x4e, 0x47, 0x0d, 0x0a, 0x1a, 0x0a])], "paste.png", {
      type: "image/png",
    });
    const okRes = await normalizeBrowserFile(okFile);
    expect(okRes.ok).toBe(true);
    if (okRes.ok && okRes.attachment.source === "inline") {
      expect(okRes.attachment.mediaType).toBe("image/png");
      expect(okRes.attachment.previewUrl.startsWith("data:image/png;base64,")).toBe(true);
    }

    const svgFile = new File(["<svg/>"], "vec.svg", { type: "image/svg+xml" });
    expect((await normalizeBrowserFile(svgFile)).ok).toBe(false);

    const oversized = {
      name: "huge.png",
      type: "image/png",
      size: MAX_USER_IMAGE_BYTES + 1,
    } as File;
    const overRes = await normalizeBrowserFile(oversized);
    expect(overRes.ok).toBe(false);
  });
});

describe("纯图提交、乐观合并、局部插标与非视觉守卫", () => {
  it("支持纯图提交、正文变更保留待发图、局部图号插入与乐观气泡附件/标题回退", () => {
    const att1 = makeAttachment({ sha256: "b".repeat(64) });

    const imageOnlyDraft: ComposerDraft = { commandId: null, text: "   ", attachments: [makePending(1)] };
    expect(resolveComposerSubmission(imageOnlyDraft)).toEqual({ kind: "message", content: "" });
    expect(applyComposerTextChange(imageOnlyDraft, "对比图 1").attachments).toHaveLength(1);
    expect(insertPendingImageRef("对比和原图", 2, 2, 1)).toEqual({
      text: "对比图 1 和原图",
      cursor: 6,
    });
    expect(plainDraft("图 1 ")).toEqual({ commandId: null, text: "图 1 " });

    const summaries = upsertAcceptedSessionSummary([], {
      ackSessionId: "sess-img",
      content: "",
      approvalMode: "auto_edit",
      attachments: [att1],
      now: 1000,
    });
    expect(summaries[0]?.title).toBe("图片消息");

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
  });

  it("非视觉模型（supportsVision === false）仅拦截待发送图片，放行纯文本与未知模型", () => {
    const noVisionStatus: RuntimeStatusDto = {
      ...readyStatus,
      profiles: readyStatus.profiles.map((p) =>
        p.id === "ant-main"
          ? { ...p, resolvedModels: { "claude-sonnet-4-5": { contextWindow: 200_000, supportsVision: false } } }
          : p,
      ),
    };
    const unknownVisionStatus: RuntimeStatusDto = {
      ...readyStatus,
      activeModel: "unknown-model",
    };
    expect(isActiveModelVisionBlocked(noVisionStatus, 1)).toBe(true);
    expect(isActiveModelVisionBlocked(noVisionStatus, 0)).toBe(false);
    expect(isActiveModelVisionBlocked(readyStatus, 1)).toBe(false);
    expect(isActiveModelVisionBlocked(unknownVisionStatus, 1)).toBe(false);
  });
});
