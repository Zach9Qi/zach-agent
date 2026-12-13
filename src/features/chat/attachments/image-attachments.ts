import type { PickedImageFileDto } from "@/types/ipc-chat";
import type { RuntimeStatusDto } from "@/types/ipc-provider";
import type { PendingImageAttachment } from "@/types/ui-chat";

export const MAX_IMAGES_PER_MESSAGE = 10;
export const MAX_IMAGE_FILE_BYTES = 5 * 1024 * 1024;
export const MAX_IMAGE_DIMENSION = 2048;

const ALLOWED_IMAGE_TYPES = new Set(["image/png", "image/jpeg", "image/webp", "image/gif"]);
const EXPORT_QUALITIES = [0.88, 0.78, 0.65] as const;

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

function makePending(
  mediaType: string,
  base64Data: string,
  width: number,
  height: number,
  byteSize: number,
): PendingImageAttachment {
  return {
    id: `pending-img-${++pendingImageCounter}`,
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
  if (!ALLOWED_IMAGE_TYPES.has(mediaType)) return { ok: false, error: `不支持的图片格式：${picked.mediaType}` };
  if (picked.width <= 0 || picked.height <= 0) return { ok: false, error: `图片尺寸无效：${picked.width}x${picked.height}` };
  const initialBytes = picked.byteSize || estimateBase64Bytes(picked.base64Data);
  if (mediaType === "image/gif") {
    if (initialBytes > MAX_IMAGE_FILE_BYTES) {
      return { ok: false, error: "GIF 图片超过 5 MiB 上限" };
    }
    return {
      ok: true,
      attachment: makePending(mediaType, picked.base64Data, picked.width, picked.height, initialBytes),
    };
  }
  const target = computeScaledDimensions(picked.width, picked.height);
  if (!target.scaled && initialBytes <= MAX_IMAGE_FILE_BYTES) {
    return {
      ok: true,
      attachment: makePending(mediaType, picked.base64Data, picked.width, picked.height, initialBytes),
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
      if (!exported) return { ok: false, error: "图片导出失败" };
      const byteSize = estimateBase64Bytes(exported.base64Data);
      if (byteSize > MAX_IMAGE_FILE_BYTES) {
        return { ok: false, error: "含透明通道图片缩放后仍超过 5 MiB 上限" };
      }
      return {
        ok: true,
        attachment: makePending("image/png", exported.base64Data, surface.width, surface.height, byteSize),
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
          attachment: makePending(candidate.mediaType, candidate.base64Data, surface.width, surface.height, byteSize),
        };
      }
    }
    return { ok: false, error: "图片压缩后仍超过 5 MiB 上限" };
  } catch {
    return { ok: false, error: "图片预处理失败" };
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
  if (!ALLOWED_IMAGE_TYPES.has(mediaType)) {
    return { ok: false, error: `仅支持 PNG、JPEG、WebP、GIF 图片：${mediaType || "未知格式"}` };
  }
  try {
    const dataUrl = await readFileAsDataUrl(file);
    const parsed = parseDataUrlBase64(dataUrl);
    if (!parsed) return { ok: false, error: "图片读取失败" };
    let width = 1;
    let height = 1;
    if (typeof Image !== "undefined") {
      const img = await loadDomImage(dataUrl);
      width = img.naturalWidth || img.width;
      height = img.naturalHeight || img.height;
    }
    return normalizePickedImage(
      { mediaType, width, height, byteSize: file.size || estimateBase64Bytes(parsed.base64Data), base64Data: parsed.base64Data },
      loader,
    );
  } catch {
    return { ok: false, error: "图片解码失败" };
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

export function isActiveModelVisionBlocked(
  status: RuntimeStatusDto | null,
  pendingCount: number,
): boolean {
  if (pendingCount <= 0 || !status?.activeProfileId || !status.activeModel) return false;
  const profile = status.profiles.find((item) => item.id === status.activeProfileId);
  return profile?.resolvedModels[status.activeModel]?.supportsVision === false;
}

export function insertPendingImageRef(text: string, start: number, end: number, index: number) {
  const insertion = `图 ${index} `;
  return { text: `${text.slice(0, start)}${insertion}${text.slice(end)}`, cursor: start + insertion.length };
}
