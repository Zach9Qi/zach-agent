import { describe, expect, it } from "vitest";

import type { PendingImageAttachment } from "@/types/ui-chat";

import {
  extractImageRefQuery,
  filterPendingImageCandidates,
  hasImageRefSegments,
  insertImageRefSegment,
  normalizeComposerSegments,
  removeAttachmentRefsFromSegments,
  replaceComposerRange,
  resolveImageMenuNavigation,
  segmentAtOffset,
  serializeComposerSegments,
  sliceComposerSegments,
  type ComposerSegment,
} from "./composer-segments";
import {
  applyComposerSegmentsChange,
  areComposerDraftsEqual,
  extractSlashQuery,
  removePendingAttachmentFromDraft,
  resolveComposerSubmission,
  type ComposerDraft,
} from "./slash-commands";

function makePending(idx: number): PendingImageAttachment {
  return {
    id: `att-${idx}`,
    source: "inline",
    mediaType: "image/png",
    base64Data: "AAAA",
    byteSize: 128,
    previewUrl: `data:image/png;base64,img${idx}`,
  };
}

describe("composer-segments 分段模型、序列化与删图重编号", () => {
  it("支持在光标处插入图片胶囊并按当前附件顺序序列化，手动文本不受影响", () => {
    const attachments = [makePending(1), makePending(2)];
    const step1 = insertImageRefSegment([{ kind: "text", text: "对比和原图" }], 2, 2, "att-1");
    expect(step1).toEqual({
      segments: [
        { kind: "text", text: "对比" },
        { kind: "image_ref", attachmentId: "att-1" },
        { kind: "text", text: " 和原图" },
      ],
      cursor: 4,
    });
    expect(serializeComposerSegments(step1.segments, attachments)).toBe("对比图 1 和原图");

    // 紧邻已有空白时不再重复追加空格。
    const step2 = insertImageRefSegment(step1.segments, 4, 4, "att-2");
    expect(serializeComposerSegments(step2.segments, attachments)).toBe("对比图 1 图 2 和原图");

    // 纯文本手打“图1”不含 image_ref 胶囊。
    const plain: ComposerSegment[] = [{ kind: "text", text: "图1 和 图 2" }];
    expect(hasImageRefSegments(plain)).toBe(false);
    expect(serializeComposerSegments(plain, attachments)).toBe("图1 和 图 2");
  });

  it("支持按逻辑偏移切片、整块删胶囊以及移除附件时清理胶囊并重编号", () => {
    const att1 = makePending(1);
    const att2 = makePending(2);
    const att3 = makePending(3);

    const segments: ComposerSegment[] = [
      { kind: "text", text: "看 " },
      { kind: "image_ref", attachmentId: "att-1" },
      { kind: "text", text: " 和 " },
      { kind: "image_ref", attachmentId: "att-3" },
      { kind: "text", text: " " },
    ];

    expect(segmentAtOffset(segments, 2)).toEqual({ kind: "image_ref", attachmentId: "att-1" });
    expect(segmentAtOffset(segments, 6)).toEqual({ kind: "image_ref", attachmentId: "att-3" });
    expect(sliceComposerSegments(segments, 2, 7)).toEqual([
      { kind: "image_ref", attachmentId: "att-1" },
      { kind: "text", text: " 和 " },
      { kind: "image_ref", attachmentId: "att-3" },
    ]);

    // Backspace 一次删掉整块 att-1 胶囊。
    const deleted = replaceComposerRange(segments, 2, 3, []);
    expect(deleted.cursor).toBe(2);
    expect(serializeComposerSegments(deleted.segments, [att1, att2, att3])).toBe("看  和 图 3 ");

    // 移除 att-1 后：att-1 胶囊及多余空格移除，att-3 顺位重编为 图 2。
    const draft: ComposerDraft = {
      commandId: null,
      text: serializeComposerSegments(segments, [att1, att2, att3]),
      segments,
      attachments: [att1, att2, att3],
    };
    const afterRemoveFirst = removePendingAttachmentFromDraft(draft, "att-1");
    expect(afterRemoveFirst.text).toBe("看 和 图 2 ");
    expect(afterRemoveFirst.segments).toEqual([
      { kind: "text", text: "看 和 " },
      { kind: "image_ref", attachmentId: "att-3" },
      { kind: "text", text: " " },
    ]);

    // 再移除 att-3 后不再残留 segments，草稿回退纯文本。
    const afterRemoveThird = removePendingAttachmentFromDraft(afterRemoveFirst, "att-3");
    expect(afterRemoveThird.segments).toBeUndefined();
    expect(afterRemoveThird.text).toBe("看 和 ");

    // 仅插了单胶囊 + 尾随空格时删图，连同尾随空格一起清空。
    expect(
      removeAttachmentRefsFromSegments(
        [
          { kind: "image_ref", attachmentId: "att-1" },
          { kind: "text", text: " " },
        ],
        [],
      ),
    ).toEqual([]);
  });

  it("含图片胶囊的草稿不误触发斜杠命令，正常序列化提交并正确判定相等性", () => {
    const att1 = makePending(1);
    const base: ComposerDraft = { commandId: null, text: "", attachments: [att1] };
    const withChip = applyComposerSegmentsChange(base, [
      { kind: "text", text: "/compare " },
      { kind: "image_ref", attachmentId: "att-1" },
    ]);
    expect(withChip.text).toBe("/compare 图 1");
    expect(extractSlashQuery(withChip)).toBeNull();
    expect(resolveComposerSubmission(withChip)).toEqual({
      kind: "message",
      content: "/compare 图 1",
    });

    const plainSameText: ComposerDraft = {
      commandId: null,
      text: "/compare 图 1",
      attachments: [att1],
    };
    expect(areComposerDraftsEqual(withChip, plainSameText)).toBe(false);

    // 删完胶囊退化为纯文本并支持自动拆分斜杠命令。
    const backToCommand = applyComposerSegmentsChange(withChip, [
      { kind: "text", text: "/compact 重点" },
    ]);
    expect(backToCommand).toEqual({
      commandId: "compact",
      text: "重点",
      attachments: [att1],
    });
  });

  it("提取 # 选图查询与过滤待发候选：支持中文紧邻、前缀过滤、跳过英文标识符与普通标签", () => {
    const attachments = [makePending(1), makePending(2), makePending(3)];

    expect(extractImageRefQuery([{ kind: "text", text: "#" }], 1, 1)).toEqual({
      query: "",
      replaceStart: 0,
      replaceEnd: 1,
    });
    expect(extractImageRefQuery([{ kind: "text", text: "对比#2" }], 4, 4)).toEqual({
      query: "2",
      replaceStart: 2,
      replaceEnd: 4,
    });
    expect(
      extractImageRefQuery(
        [
          { kind: "image_ref", attachmentId: "att-1" },
          { kind: "text", text: "#图" },
        ],
        3,
        3,
      ),
    ).toEqual({
      query: "图",
      replaceStart: 1,
      replaceEnd: 3,
    });

    // 跳过英文/数字标识符、双 #、跨空白、非折叠选区。
    expect(extractImageRefQuery([{ kind: "text", text: "C#" }], 2, 2)).toBeNull();
    expect(extractImageRefQuery([{ kind: "text", text: "foo#1" }], 5, 5)).toBeNull();
    expect(extractImageRefQuery([{ kind: "text", text: "##1" }], 3, 3)).toBeNull();
    expect(extractImageRefQuery([{ kind: "text", text: "#1 " }], 3, 3)).toBeNull();
    expect(extractImageRefQuery([{ kind: "text", text: "#1" }], 0, 2)).toBeNull();

    // 候选过滤：空串/图/数字/img2 命中，非序号普通词返回空列表。
    expect(filterPendingImageCandidates(attachments, "").map((c) => c.index)).toEqual([1, 2, 3]);
    expect(filterPendingImageCandidates(attachments, "图").map((c) => c.index)).toEqual([1, 2, 3]);
    expect(filterPendingImageCandidates(attachments, "图2").map((c) => c.index)).toEqual([2]);
    expect(filterPendingImageCandidates(attachments, "img3").map((c) => c.index)).toEqual([3]);
    expect(filterPendingImageCandidates(attachments, "todo")).toEqual([]);

    // 键盘导航循环与首尾跳转。
    expect(resolveImageMenuNavigation("ArrowDown", 3, 2)).toEqual({ handled: true, targetIndex: 0 });
    expect(resolveImageMenuNavigation("ArrowUp", 3, 0)).toEqual({ handled: true, targetIndex: 2 });
    expect(resolveImageMenuNavigation("Home", 3, 2)).toEqual({ handled: true, targetIndex: 0 });
    expect(resolveImageMenuNavigation("End", 3, 0)).toEqual({ handled: true, targetIndex: 2 });
    expect(resolveImageMenuNavigation("Escape", 3, 0)).toEqual({ handled: false });
    expect(normalizeComposerSegments([{ kind: "text", text: "" }])).toEqual([]);
  });
});
