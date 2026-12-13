import type { PickedImageFileDto, SessionAttachmentDto } from "@/types/ipc-chat";
import type { RuntimeStatusDto } from "@/types/ipc-provider";
import type { ChatMessage, PendingImageAttachment } from "@/types/ui-chat";

import type { ComposerDraft } from "../composer/slash-commands";

export const MAX_IMAGES_PER_MESSAGE = 10;
export const MAX_IMAGE_FILE_BYTES = 5 * 1024 * 1024;
export const MAX_IMAGE_DIMENSION = 2048;

const MEDIA_TYPE_EXTENSION: Readonly<Record<string, string>> = {
  "image/png": "png",
  "image/jpeg": "jpg",
  "image/webp": "webp",
  "image/gif": "gif",
};
const EXTENSION_MEDIA_TYPE: Readonly<Record<string, string>> = {
  png: "image/png",
  jpg: "image/jpeg",
  jpeg: "image/jpeg",
  webp: "image/webp",
  gif: "image/gif",
};
const ALLOWED_IMAGE_TYPES = new Set(Object.keys(MEDIA_TYPE_EXTENSION));
const EXPORT_QUALITIES = [0.88, 0.78, 0.65] as const;
const IMAGE_REF_TOKEN_RE = /(?<![A-Za-z0-9_#])#([1-9]\d*)(?![A-Za-z0-9_])/g;
const MENTION_TRIGGER_RE = /(?:^|[^A-Za-z0-9_@#])([@#])([^\s@#]*)$/;

let pendingImageCounter = 0;

export interface RasterSurface {
  width: number;
  height: number;
  hasAlpha: () => boolean;
  exportBase64: (mediaType: string, quality?: number) => { mediaType: string; base64Data: string } | null;
}

export type RasterLoader = (dataUrl: string, targetW: number, targetH: number) => Promise<RasterSurface>;

export type NormalizedImageResult =
  | { ok: true; attachment: PendingImageAttachment }
  | { ok: false; error: string };

export function computeScaledDimensions(width: number, height: number, maxDim = MAX_IMAGE_DIMENSION) {
  const longest = Math.max(width, height);
  if (longest <= maxDim) return { width, height, scaled: false };
  const scale = maxDim / longest;
  return {
    width: Math.max(1, Math.round(width * scale)),
    height: Math.max(1, Math.round(height * scale)),
    scaled: true,
  };
}

export function estimateBase64Bytes(base64: string): number {
  const len = base64.length;
  if (len === 0) return 0;
  const padding = base64.endsWith("==") ? 2 : base64.endsWith("=") ? 1 : 0;
  return Math.max(0, Math.floor((len * 3) / 4) - padding);
}

export function detectAlphaChannel(rgba: Uint8ClampedArray): boolean {
  for (let i = 3; i < rgba.length; i += 4) {
    if ((rgba[i] ?? 255) < 255) return true;
  }
  return false;
}

function parseDataUrlBase64(dataUrl: string): { mediaType: string; base64Data: string } | null {
  const match = /^data:([^;,]+);base64,([\s\S]+)$/.exec(dataUrl);
  return match?.[1] && match[2] ? { mediaType: match[1].toLowerCase(), base64Data: match[2] } : null;
}

function loadDomImage(src: string): Promise<HTMLImageElement> {
  return new Promise((resolve, reject) => {
    const img = new Image();
    img.onload = () => resolve(img);
    img.onerror = () => reject(new Error("图片解码失败"));
    img.src = src;
  });
}

async function defaultBrowserRasterLoader(
  dataUrl: string,
  targetW: number,
  targetH: number,
): Promise<RasterSurface> {
  const img = await loadDomImage(dataUrl);
  // 浏览器解码后的 naturalWidth/naturalHeight 已包含 EXIF 方向旋转，
  // 必须按实际显示方向重新计算缩放尺寸，避免竖拍照片按未旋转 SOF 宽高绘制被拉伸。
  const naturalW = img.naturalWidth || img.width;
  const naturalH = img.naturalHeight || img.height;
  const resolved =
    naturalW > 0 && naturalH > 0
      ? computeScaledDimensions(naturalW, naturalH)
      : { width: targetW, height: targetH };
  const canvas = document.createElement("canvas");
  canvas.width = resolved.width;
  canvas.height = resolved.height;
  const ctx = canvas.getContext("2d");
  if (!ctx) throw new Error("Canvas 上下文不可用");
  ctx.drawImage(img, 0, 0, resolved.width, resolved.height);
  return {
    width: resolved.width,
    height: resolved.height,
    hasAlpha: () => detectAlphaChannel(ctx.getImageData(0, 0, resolved.width, resolved.height).data),
    exportBase64: (mediaType, quality) => parseDataUrlBase64(canvas.toDataURL(mediaType, quality)),
  };
}

/** 重编码切换输出格式后同步改写文件名后缀，保证可通过后端扩展名与魔数一致性校验。 */
export function alignFilenameExtension(filename: string, mediaType: string): string {
  const normalizedType = mediaType.toLowerCase();
  const targetExt = MEDIA_TYPE_EXTENSION[normalizedType];
  if (!targetExt) return filename;
  const trimmed = filename.trim();
  if (!trimmed || trimmed === "." || trimmed === "..") return `image.${targetExt}`;
  const dotIdx = trimmed.lastIndexOf(".");
  if (dotIdx === -1) return trimmed;
  const rawExt = trimmed.slice(dotIdx + 1).toLowerCase();
  if (EXTENSION_MEDIA_TYPE[rawExt] === normalizedType) return trimmed;
  const stem = trimmed.slice(0, dotIdx);
  if (rawExt === "" || EXTENSION_MEDIA_TYPE[rawExt] !== undefined) {
    return `${stem}.${targetExt}`;
  }
  return `${trimmed}.${targetExt}`;
}

function makePending(
  filename: string,
  mediaType: string,
  base64Data: string,
  width: number,
  height: number,
  byteSize: number,
): PendingImageAttachment {
  return {
    id: `pending-img-${++pendingImageCounter}`,
    filename,
    mediaType,
    base64Data,
    width,
    height,
    byteSize,
    previewUrl: `data:${mediaType};base64,${base64Data}`,
  };
}

export async function normalizePickedImage(
  picked: PickedImageFileDto,
  loader: RasterLoader = defaultBrowserRasterLoader,
): Promise<NormalizedImageResult> {
  const mediaType = picked.mediaType.toLowerCase();
  if (!ALLOWED_IMAGE_TYPES.has(mediaType)) return { ok: false, error: `不支持的图片格式：${picked.filename}` };
  if (picked.width <= 0 || picked.height <= 0) return { ok: false, error: `图片尺寸无效：${picked.filename}` };
  const initialBytes = picked.byteSize || estimateBase64Bytes(picked.base64Data);
  if (mediaType === "image/gif") {
    if (initialBytes > MAX_IMAGE_FILE_BYTES) {
      return { ok: false, error: `GIF 图片「${picked.filename}」超过 5 MiB 上限` };
    }
    return {
      ok: true,
      attachment: makePending(picked.filename, mediaType, picked.base64Data, picked.width, picked.height, initialBytes),
    };
  }
  const target = computeScaledDimensions(picked.width, picked.height);
  if (!target.scaled && initialBytes <= MAX_IMAGE_FILE_BYTES) {
    return {
      ok: true,
      attachment: makePending(picked.filename, mediaType, picked.base64Data, picked.width, picked.height, initialBytes),
    };
  }
  try {
    const surface = await loader(`data:${mediaType};base64,${picked.base64Data}`, target.width, target.height);
    const hasAlpha = (mediaType === "image/png" || mediaType === "image/webp") && surface.hasAlpha();
    if (hasAlpha) {
      if (mediaType === "image/webp") {
        for (const quality of EXPORT_QUALITIES) {
          const webpOut = surface.exportBase64("image/webp", quality);
          if (webpOut?.mediaType === "image/webp") {
            const webpBytes = estimateBase64Bytes(webpOut.base64Data);
            if (webpBytes <= MAX_IMAGE_FILE_BYTES) {
              return {
                ok: true,
                attachment: makePending(
                  alignFilenameExtension(picked.filename, "image/webp"),
                  "image/webp",
                  webpOut.base64Data,
                  surface.width,
                  surface.height,
                  webpBytes,
                ),
              };
            }
          }
        }
      }
      const exported = surface.exportBase64("image/png");
      if (!exported) return { ok: false, error: `图片「${picked.filename}」导出失败` };
      const byteSize = estimateBase64Bytes(exported.base64Data);
      if (byteSize > MAX_IMAGE_FILE_BYTES) {
        return { ok: false, error: `含透明通道图片「${picked.filename}」缩放后仍超过 5 MiB 上限` };
      }
      return {
        ok: true,
        attachment: makePending(alignFilenameExtension(picked.filename, "image/png"), "image/png", exported.base64Data, surface.width, surface.height, byteSize),
      };
    }
    const preferredType = mediaType === "image/webp" ? "image/webp" : "image/jpeg";
    for (const quality of EXPORT_QUALITIES) {
      const preferred = surface.exportBase64(preferredType, quality);
      const candidate =
        preferred && preferred.mediaType === preferredType
          ? preferred
          : surface.exportBase64("image/jpeg", quality);
      if (!candidate || !ALLOWED_IMAGE_TYPES.has(candidate.mediaType)) continue;
      const byteSize = estimateBase64Bytes(candidate.base64Data);
      if (byteSize <= MAX_IMAGE_FILE_BYTES) {
        return {
          ok: true,
          attachment: makePending(alignFilenameExtension(picked.filename, candidate.mediaType), candidate.mediaType, candidate.base64Data, surface.width, surface.height, byteSize),
        };
      }
    }
    return { ok: false, error: `图片「${picked.filename}」压缩后仍超过 5 MiB 上限` };
  } catch {
    return { ok: false, error: `图片「${picked.filename}」预处理失败` };
  }
}

function readFileAsDataUrl(file: File): Promise<string> {
  return new Promise((resolve, reject) => {
    const reader = new FileReader();
    reader.onload = () => (typeof reader.result === "string" ? resolve(reader.result) : reject(new Error("读取失败")));
    reader.onerror = () => reject(new Error("读取失败"));
    reader.readAsDataURL(file);
  });
}

export async function normalizeBrowserFile(
  file: File,
  loader: RasterLoader = defaultBrowserRasterLoader,
): Promise<NormalizedImageResult> {
  const mediaType = file.type.toLowerCase();
  const ext = mediaType === "image/jpeg" ? "jpg" : (mediaType.split("/")[1] ?? "png");
  const filename = file.name.trim() || `pasted-image.${ext}`;
  if (!ALLOWED_IMAGE_TYPES.has(mediaType)) {
    return { ok: false, error: `仅支持 PNG、JPEG、WebP、GIF 图片：${filename}` };
  }
  try {
    const dataUrl = await readFileAsDataUrl(file);
    const parsed = parseDataUrlBase64(dataUrl);
    if (!parsed) return { ok: false, error: `图片「${filename}」读取失败` };
    let width = 1;
    let height = 1;
    if (typeof Image !== "undefined") {
      const img = await loadDomImage(dataUrl);
      width = img.naturalWidth || img.width;
      height = img.naturalHeight || img.height;
    }
    return normalizePickedImage(
      { filename, mediaType, width, height, byteSize: file.size || estimateBase64Bytes(parsed.base64Data), base64Data: parsed.base64Data },
      loader,
    );
  } catch {
    return { ok: false, error: `图片「${filename}」解码失败` };
  }
}

export function mergePendingAttachments(
  existing: readonly PendingImageAttachment[],
  incoming: readonly PendingImageAttachment[],
  rejectedCount = 0,
  incomingErrors: readonly string[] = [],
): { next: PendingImageAttachment[]; error: string | null } {
  const remaining = Math.max(0, MAX_IMAGES_PER_MESSAGE - existing.length);
  const accepted = incoming.slice(0, remaining);
  const overflow = incoming.length - accepted.length;
  const errors = [...incomingErrors];
  if (overflow > 0) {
    errors.push(`单条消息最多附加 ${MAX_IMAGES_PER_MESSAGE} 张图片，已忽略多余的 ${overflow} 张`);
  } else if (rejectedCount > 0 && errors.length === 0) {
    errors.push(`已跳过 ${rejectedCount} 张不符合要求的图片`);
  }
  return { next: [...existing, ...accepted], error: errors.length > 0 ? errors.join("；") : null };
}

export function collectSessionAttachments(messages: readonly ChatMessage[]): SessionAttachmentDto[] {
  const list: SessionAttachmentDto[] = [];
  for (const message of messages) {
    if (message.attachments) list.push(...message.attachments);
  }
  return list.sort((a, b) => a.seqNo - b.seqNo);
}

export function nextAttachmentSeqNo(sessionAttachments: readonly SessionAttachmentDto[]): number {
  let maxSeq = 0;
  for (const att of sessionAttachments) {
    if (att.seqNo > maxSeq) maxSeq = att.seqNo;
  }
  return maxSeq + 1;
}

export function isActiveModelVisionBlocked(
  status: RuntimeStatusDto | null,
  pendingCount: number,
  referencedIds: readonly string[],
  sessionAttachments: readonly SessionAttachmentDto[],
  missingAttachmentIds?: ReadonlySet<string>,
): boolean {
  if (!status?.activeProfileId || !status.activeModel) return false;
  const profile = status.profiles.find((item) => item.id === status.activeProfileId);
  if (profile?.resolvedModels[status.activeModel]?.supportsVision !== false) return false;
  if (pendingCount > 0) return true;
  if (referencedIds.length === 0) return false;
  const activeIds = new Set(
    sessionAttachments
      .filter((a) => !missingAttachmentIds?.has(a.id))
      .map((a) => a.id),
  );
  return referencedIds.some((id) => activeIds.has(id));
}

export type ImageRefSegment =
  | { kind: "text"; value: string }
  | { kind: "ref"; seqNo: number; raw: string };

export function splitImageRefTokens(text: string, knownSeqNos: ReadonlySet<number>): ImageRefSegment[] {
  if (knownSeqNos.size === 0 || !text.includes("#")) return [{ kind: "text", value: text }];
  const out: ImageRefSegment[] = [];
  let cursor = 0;
  IMAGE_REF_TOKEN_RE.lastIndex = 0;
  let match: RegExpExecArray | null;
  while ((match = IMAGE_REF_TOKEN_RE.exec(text)) !== null) {
    const seqNo = Number(match[1]);
    if (!knownSeqNos.has(seqNo)) continue;
    if (match.index > cursor) out.push({ kind: "text", value: text.slice(cursor, match.index) });
    out.push({ kind: "ref", seqNo, raw: match[0] });
    cursor = match.index + match[0].length;
  }
  if (cursor < text.length) out.push({ kind: "text", value: text.slice(cursor) });
  return out.length > 0 ? out : [{ kind: "text", value: text }];
}

export interface AttachmentMentionTrigger {
  start: number;
  end: number;
  query: string;
}

export function extractAttachmentMention(draft: ComposerDraft, cursor: number): AttachmentMentionTrigger | null {
  if (draft.commandId !== null) return null;
  const safeCursor = Math.max(0, Math.min(cursor, draft.text.length));
  const match = MENTION_TRIGGER_RE.exec(draft.text.slice(0, safeCursor));
  if (!match?.[1]) return null;
  const query = match[2] ?? "";
  return { start: safeCursor - query.length - 1, end: safeCursor, query };
}

export interface AttachmentMentionCandidate {
  key: string;
  kind: "history" | "pending";
  seqNo: number;
  filename: string;
  missing: boolean;
  attachment?: SessionAttachmentDto;
  previewUrl?: string;
}

export function buildAttachmentCandidates(
  sessionAttachments: readonly SessionAttachmentDto[],
  pendingAttachments: readonly PendingImageAttachment[],
  query: string,
  missingAttachmentIds?: ReadonlySet<string>,
): AttachmentMentionCandidate[] {
  const startSeq = nextAttachmentSeqNo(sessionAttachments);
  const all: AttachmentMentionCandidate[] = [
    ...sessionAttachments.map((att) => ({
      key: `history:${att.id}`,
      kind: "history" as const,
      seqNo: att.seqNo,
      filename: att.filename,
      missing: missingAttachmentIds?.has(att.id) ?? false,
      attachment: att,
    })),
    ...pendingAttachments.map((att, idx) => ({
      key: `pending:${att.id}`,
      kind: "pending" as const,
      seqNo: startSeq + idx,
      filename: att.filename,
      missing: false,
      previewUrl: att.previewUrl,
    })),
  ];
  const needle = query.trim().toLowerCase();
  if (!needle) return all;
  return all.filter(
    (item) => `#${item.seqNo}`.includes(needle) || item.filename.toLowerCase().includes(needle),
  );
}

export function insertAttachmentRef(text: string, start: number, end: number, seqNo: number) {
  const insertion = `#${seqNo} `;
  return { text: `${text.slice(0, start)}${insertion}${text.slice(end)}`, cursor: start + insertion.length };
}

export function pruneRemovedReferencedIds(
  nextText: string,
  referencedIds: readonly string[] | undefined,
  sessionAttachments: readonly SessionAttachmentDto[],
): string[] | undefined {
  if (!referencedIds || referencedIds.length === 0) return undefined;
  const seqById = new Map(sessionAttachments.map((att) => [att.id, att.seqNo]));
  const presentSeqs = new Set<number>();
  IMAGE_REF_TOKEN_RE.lastIndex = 0;
  let match: RegExpExecArray | null;
  while ((match = IMAGE_REF_TOKEN_RE.exec(nextText)) !== null) presentSeqs.add(Number(match[1]));
  const kept = referencedIds.filter((id) => {
    const seqNo = seqById.get(id);
    return seqNo !== undefined && presentSeqs.has(seqNo);
  });
  return kept.length > 0 ? kept : undefined;
}

export function formatAttachmentBytes(bytes: number): string {
  if (bytes < 1024) return `${bytes} B`;
  if (bytes < 1024 * 1024) return `${Math.round(bytes / 1024)} KB`;
  return `${(bytes / (1024 * 1024)).toFixed(1)} MB`;
}

export function recordLruCacheHit(order: string[], id: string): void {
  const idx = order.indexOf(id);
  if (idx !== -1) order.splice(idx, 1);
  order.push(id);
}

export function trimLruKeys(order: string[], maxSize: number): string[] {
  const evicted: string[] = [];
  while (order.length > maxSize) {
    const oldest = order.shift();
    if (oldest !== undefined) evicted.push(oldest);
  }
  return evicted;
}

export function observeElementInView(el: Element, onVisibleChange: (visible: boolean) => void): () => void {
  const observer = new IntersectionObserver(
    (entries) => onVisibleChange(entries.some((entry) => entry.isIntersecting)),
    { rootMargin: "200px 0px" },
  );
  observer.observe(el);
  return () => observer.disconnect();
}
