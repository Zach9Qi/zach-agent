import { attachmentUrl } from "@/services/chat";
import type { PickedImageFileDto } from "@/types/ipc-chat";
import type { RuntimeStatusDto } from "@/types/ipc-provider";
import type { PendingImageAttachment } from "@/types/ui-chat";

export const MAX_IMAGES_PER_MESSAGE = 10;
export const MAX_USER_IMAGE_BYTES = 20 * 1024 * 1024;

const ALLOWED_IMAGE_TYPES = new Set(["image/png", "image/jpeg", "image/webp", "image/gif"]);
const SHA256_HEX_RE = /^[0-9a-f]{64}$/;

let pendingImageCounter = 0;

export type NormalizedImageResult =
  | { ok: true; attachment: PendingImageAttachment }
  | { ok: false; error: string };

export function estimateBase64Bytes(base64: string): number {
  const len = base64.length;
  if (len === 0) return 0;
  const padding = base64.endsWith("==") ? 2 : base64.endsWith("=") ? 1 : 0;
  return Math.max(0, Math.floor((len * 3) / 4) - padding);
}

function parseDataUrlBase64(dataUrl: string): { mediaType: string; base64Data: string } | null {
  const match = /^data:([^;,]+);base64,([\s\S]+)$/.exec(dataUrl);
  return match?.[1] && match[2] ? { mediaType: match[1].toLowerCase(), base64Data: match[2] } : null;
}

function readFileAsDataUrl(file: File): Promise<string> {
  return new Promise((resolve, reject) => {
    const reader = new FileReader();
    reader.onload = () => (typeof reader.result === "string" ? resolve(reader.result) : reject(new Error("读取失败")));
    reader.onerror = () => reject(new Error("读取失败"));
    reader.readAsDataURL(file);
  });
}

export function normalizePickedImage(picked: PickedImageFileDto): NormalizedImageResult {
  const mediaType = picked.mediaType.toLowerCase();
  if (!ALLOWED_IMAGE_TYPES.has(mediaType)) {
    return { ok: false, error: `不支持的图片格式：${picked.mediaType}` };
  }
  if (!SHA256_HEX_RE.test(picked.sha256)) {
    return { ok: false, error: "图片引用摘要无效" };
  }
  if (picked.width <= 0 || picked.height <= 0) {
    return { ok: false, error: `图片尺寸无效：${picked.width}x${picked.height}` };
  }
  if (picked.byteSize <= 0 || picked.byteSize > MAX_USER_IMAGE_BYTES) {
    return { ok: false, error: "图片大小超过 20 MiB 限制或为空" };
  }
  return {
    ok: true,
    attachment: {
      id: `pending-img-${++pendingImageCounter}`,
      source: "blob_ref",
      sha256: picked.sha256,
      mediaType,
      width: picked.width,
      height: picked.height,
      byteSize: picked.byteSize,
    },
  };
}

export async function normalizeBrowserFile(file: File): Promise<NormalizedImageResult> {
  const mediaType = file.type.toLowerCase();
  if (!ALLOWED_IMAGE_TYPES.has(mediaType)) {
    return { ok: false, error: `仅支持 PNG、JPEG、WebP、GIF 图片：${mediaType || "未知格式"}` };
  }
  if (file.size > MAX_USER_IMAGE_BYTES) {
    return { ok: false, error: "图片大小超过 20 MiB 上限" };
  }
  try {
    const dataUrl = await readFileAsDataUrl(file);
    const parsed = parseDataUrlBase64(dataUrl);
    if (!parsed) return { ok: false, error: "图片读取失败" };
    const decodedBytes = estimateBase64Bytes(parsed.base64Data);
    const byteSize = file.size > 0 ? file.size : decodedBytes;
    if (decodedBytes <= 0 || byteSize > MAX_USER_IMAGE_BYTES) {
      return { ok: false, error: "图片大小为空或超过 20 MiB 上限" };
    }
    return {
      ok: true,
      attachment: {
        id: `pending-img-${++pendingImageCounter}`,
        source: "inline",
        mediaType,
        base64Data: parsed.base64Data,
        byteSize,
        previewUrl: dataUrl,
      },
    };
  } catch {
    return { ok: false, error: "图片读取失败" };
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

export function resolvePendingAttachmentUrl(item: PendingImageAttachment): string | null {
  return item.source === "blob_ref"
    ? attachmentUrl(item.sha256, item.mediaType)
    : item.previewUrl;
}
