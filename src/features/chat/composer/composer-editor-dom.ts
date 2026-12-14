// 输入舱富文本编辑器（contentEditable）的 DOM 解析、协调与逻辑选区映射工具（T-144）。
// 与 ComposerEditor.tsx 分离以保持 React Fast Refresh 规范并隔离低层 Range 操作。

import {
  normalizeComposerSegments,
  segmentsLength,
  type ComposerSegment,
} from "./composer-segments";

export interface ChipHostEntry {
  readonly key: string;
  readonly attachmentId: string;
  readonly element: HTMLSpanElement;
}

export interface EditorSelection {
  readonly start: number;
  readonly end: number;
}

export interface ChipHostStore {
  subscribe: (listener: () => void) => () => void;
  getSnapshot: () => readonly ChipHostEntry[];
  setEntries: (next: readonly ChipHostEntry[]) => void;
}

let chipHostSeq = 0;

export function createChipHostStore(): ChipHostStore {
  let entries: readonly ChipHostEntry[] = [];
  const listeners = new Set<() => void>();

  return {
    subscribe(listener) {
      listeners.add(listener);
      return () => {
        listeners.delete(listener);
      };
    },
    getSnapshot() {
      return entries;
    },
    setEntries(next) {
      if (
        entries.length === next.length &&
        entries.every(
          (item, i) =>
            item.key === next[i]?.key &&
            item.attachmentId === next[i]?.attachmentId &&
            item.element === next[i]?.element,
        )
      ) {
        return;
      }
      entries = next;
      for (const listener of listeners) {
        listener();
      }
    },
  };
}

export function createChipHostElement(attachmentId: string): ChipHostEntry {
  const key = `img-chip-${++chipHostSeq}`;
  const element = document.createElement("span");
  element.contentEditable = "false";
  element.dataset.imageRefId = attachmentId;
  element.dataset.imageChipKey = key;
  element.className = "mx-0.5 inline-flex align-middle select-none";
  return { key, attachmentId, element };
}

function isBlockTag(tag: string): boolean {
  return tag === "div" || tag === "p";
}

function isTrailingSentinelBr(node: Node): boolean {
  return (
    node.nodeType === Node.ELEMENT_NODE &&
    (node as HTMLElement).tagName.toLowerCase() === "br" &&
    (node as HTMLElement).dataset.editorTrailingBr === "true"
  );
}

function isSoleEmptyRootBr(root: HTMLElement, node: Node): boolean {
  return (
    node.nodeType === Node.ELEMENT_NODE &&
    (node as HTMLElement).tagName.toLowerCase() === "br" &&
    node.parentNode === root &&
    root.childNodes.length === 1
  );
}

function isChipHostElement(node: Node): node is HTMLSpanElement {
  return (
    node.nodeType === Node.ELEMENT_NODE &&
    (node as HTMLElement).tagName.toLowerCase() === "span" &&
    typeof (node as HTMLElement).dataset.imageRefId === "string" &&
    (node as HTMLElement).dataset.imageRefId !== ""
  );
}

export interface ParsedEditorDom {
  readonly segments: ComposerSegment[];
  readonly chipHosts: ChipHostEntry[];
  readonly hasNonCanonicalDom: boolean;
}

export function parseEditorDom(
  root: HTMLElement,
  validAttachmentIds?: ReadonlySet<string>,
): ParsedEditorDom {
  const raw: ComposerSegment[] = [];
  const chipHosts: ChipHostEntry[] = [];
  let emittedAny = false;
  let hasNonCanonicalDom = false;
  let trailingBrCount = 0;

  const rootChildren = Array.from(root.childNodes);

  const walk = (node: Node, insideBlock: boolean, isRootDirect: boolean, rootIndex: number) => {
    if (node.nodeType === Node.TEXT_NODE) {
      const value = (node.nodeValue ?? "").replace(/\r\n?/g, "\n");
      if (value !== "") {
        if (isRootDirect && rootIndex > 0 && rootChildren[rootIndex - 1]?.nodeType === Node.TEXT_NODE) {
          hasNonCanonicalDom = true;
        }
        raw.push({ kind: "text", text: value });
        emittedAny = true;
      } else if (isRootDirect) {
        hasNonCanonicalDom = true;
      }
      return;
    }

    if (node.nodeType !== Node.ELEMENT_NODE) {
      hasNonCanonicalDom = true;
      return;
    }

    if (isChipHostElement(node)) {
      const attachmentId = node.dataset.imageRefId ?? "";
      if (validAttachmentIds && !validAttachmentIds.has(attachmentId)) {
        hasNonCanonicalDom = true;
        return;
      }
      if (!isRootDirect) {
        hasNonCanonicalDom = true;
      }
      let key = node.dataset.imageChipKey;
      if (!key) {
        key = `img-chip-${++chipHostSeq}`;
        node.dataset.imageChipKey = key;
      }
      raw.push({ kind: "image_ref", attachmentId });
      chipHosts.push({ key, attachmentId, element: node });
      emittedAny = true;
      return;
    }

    const el = node as HTMLElement;
    const tag = el.tagName.toLowerCase();

    if (tag === "br") {
      if (el.dataset.editorTrailingBr === "true") {
        trailingBrCount += 1;
        if (!isRootDirect || rootIndex !== rootChildren.length - 1 || trailingBrCount > 1) {
          hasNonCanonicalDom = true;
        }
        return;
      }
      hasNonCanonicalDom = true;
      if (isSoleEmptyRootBr(root, el)) {
        return;
      }
      if (insideBlock && el.parentNode && el.parentNode.childNodes.length === 1) {
        return;
      }
      raw.push({ kind: "text", text: "\n" });
      emittedAny = true;
      return;
    }

    hasNonCanonicalDom = true;

    if (isBlockTag(tag)) {
      if (emittedAny) {
        raw.push({ kind: "text", text: "\n" });
      }
      emittedAny = true;
      for (const child of Array.from(el.childNodes)) {
        walk(child, true, false, -1);
      }
      return;
    }

    for (const child of Array.from(el.childNodes)) {
      walk(child, insideBlock, false, -1);
    }
  };

  for (let i = 0; i < rootChildren.length; i += 1) {
    const child = rootChildren[i];
    if (child) walk(child, false, true, i);
  }

  const segments = normalizeComposerSegments(raw);
  const lastSegment = segments.at(-1);
  const expectsTrailingBr = Boolean(lastSegment?.kind === "text" && lastSegment.text.endsWith("\n"));
  if (trailingBrCount !== (expectsTrailingBr ? 1 : 0)) {
    hasNonCanonicalDom = true;
  }

  return {
    segments,
    chipHosts,
    hasNonCanonicalDom,
  };
}

function measureLogicalOffsetToPoint(
  root: HTMLElement,
  targetNode: Node,
  targetOffset: number,
): number {
  let offset = 0;
  let emittedAny = false;
  let found = false;

  const visit = (node: Node, insideBlock: boolean): void => {
    if (found) return;

    if (node.nodeType === Node.TEXT_NODE) {
      const value = (node.nodeValue ?? "").replace(/\r\n?/g, "\n");
      if (node === targetNode) {
        offset += Math.max(0, Math.min(targetOffset, value.length));
        found = true;
        return;
      }
      if (value !== "") {
        offset += value.length;
        emittedAny = true;
      }
      return;
    }

    if (node.nodeType !== Node.ELEMENT_NODE) return;

    if (isChipHostElement(node)) {
      if (node === targetNode || node.contains(targetNode)) {
        if (node === targetNode && targetOffset === 0) {
          found = true;
          return;
        }
        offset += 1;
        found = true;
        return;
      }
      offset += 1;
      emittedAny = true;
      return;
    }

    const el = node as HTMLElement;
    const tag = el.tagName.toLowerCase();

    if (tag === "br") {
      if (node === targetNode) {
        found = true;
        return;
      }
      if (el.dataset.editorTrailingBr === "true") return;
      if (isSoleEmptyRootBr(root, el)) return;
      if (insideBlock && el.parentNode && el.parentNode.childNodes.length === 1) return;
      offset += 1;
      emittedAny = true;
      return;
    }

    const isBlock = node !== root && isBlockTag(tag);
    if (isBlock) {
      if (emittedAny) {
        offset += 1;
      }
      emittedAny = true;
    }

    const children = Array.from(el.childNodes);
    if (node === targetNode) {
      const limit = Math.max(0, Math.min(targetOffset, children.length));
      for (let i = 0; i < limit; i += 1) {
        const child = children[i];
        if (child) visit(child, isBlock || insideBlock);
        if (found) return;
      }
      found = true;
      return;
    }

    for (const child of children) {
      visit(child, isBlock || insideBlock);
      if (found) return;
    }
  };

  visit(root, false);
  return offset;
}

export function getEditorSelection(root: HTMLElement): EditorSelection | null {
  const selection = window.getSelection();
  if (!selection || selection.rangeCount === 0) return null;
  const range = selection.getRangeAt(0);
  if (!root.contains(range.startContainer) || !root.contains(range.endContainer)) {
    return null;
  }
  const a = measureLogicalOffsetToPoint(root, range.startContainer, range.startOffset);
  const b = measureLogicalOffsetToPoint(root, range.endContainer, range.endOffset);
  return a <= b ? { start: a, end: b } : { start: b, end: a };
}

function resolveDomPointFromLogicalOffset(
  root: HTMLElement,
  logicalOffset: number,
): { readonly node: Node; readonly offset: number } {
  let remaining = Math.max(0, logicalOffset);
  const children = Array.from(root.childNodes);
  let lastNonSentinelIndex = 0;

  for (let i = 0; i < children.length; i += 1) {
    const child = children[i];
    if (!child || isTrailingSentinelBr(child) || isSoleEmptyRootBr(root, child)) {
      continue;
    }
    lastNonSentinelIndex = i + 1;

    if (child.nodeType === Node.TEXT_NODE) {
      const len = (child.nodeValue ?? "").length;
      if (remaining <= len) {
        return { node: child, offset: remaining };
      }
      remaining -= len;
      continue;
    }

    if (isChipHostElement(child)) {
      if (remaining === 0) {
        return { node: root, offset: i };
      }
      remaining -= 1;
      if (remaining === 0) {
        const next = children[i + 1];
        if (next && next.nodeType === Node.TEXT_NODE) {
          return { node: next, offset: 0 };
        }
        return { node: root, offset: i + 1 };
      }
      continue;
    }

    if (child.nodeType === Node.ELEMENT_NODE && (child as HTMLElement).tagName.toLowerCase() === "br") {
      if (remaining === 0) {
        return { node: root, offset: i };
      }
      remaining -= 1;
      if (remaining === 0) {
        return { node: root, offset: i + 1 };
      }
    }
  }

  for (let i = lastNonSentinelIndex - 1; i >= 0; i -= 1) {
    const child = children[i];
    if (!child || isTrailingSentinelBr(child) || isSoleEmptyRootBr(root, child)) continue;
    if (child.nodeType === Node.TEXT_NODE) {
      return { node: child, offset: (child.nodeValue ?? "").length };
    }
    return { node: root, offset: i + 1 };
  }

  return { node: root, offset: 0 };
}

export function setEditorSelection(root: HTMLElement, start: number, end: number = start): void {
  const selection = window.getSelection();
  if (!selection) return;
  const clampedStart = Math.max(0, start);
  const clampedEnd = Math.max(clampedStart, end);
  const startPoint = resolveDomPointFromLogicalOffset(root, clampedStart);
  const endPoint =
    clampedStart === clampedEnd
      ? startPoint
      : resolveDomPointFromLogicalOffset(root, clampedEnd);
  const range = document.createRange();
  range.setStart(startPoint.node, startPoint.offset);
  range.setEnd(endPoint.node, endPoint.offset);
  selection.removeAllRanges();
  selection.addRange(range);
}

export function clampSelectionToSegments(
  selection: EditorSelection,
  segments: readonly ComposerSegment[],
): EditorSelection {
  const total = segmentsLength(segments);
  const start = Math.max(0, Math.min(selection.start, total));
  const end = Math.max(start, Math.min(selection.end, total));
  return { start, end };
}

export function reconcileEditorDom(
  root: HTMLElement,
  segments: readonly ComposerSegment[],
  existingHosts: readonly ChipHostEntry[],
): ChipHostEntry[] {
  const buckets = new Map<string, ChipHostEntry[]>();
  for (const host of existingHosts) {
    const list = buckets.get(host.attachmentId);
    if (list) list.push(host);
    else buckets.set(host.attachmentId, [host]);
  }

  const desiredNodes: Node[] = [];
  const nextHosts: ChipHostEntry[] = [];

  for (const segment of segments) {
    if (segment.kind === "text") {
      if (segment.text !== "") {
        desiredNodes.push(document.createTextNode(segment.text));
      }
    } else {
      const reused = buckets.get(segment.attachmentId)?.shift();
      const host = reused ?? createChipHostElement(segment.attachmentId);
      desiredNodes.push(host.element);
      nextHosts.push(host);
    }
  }

  const lastSegment = segments.at(-1);
  if (lastSegment?.kind === "text" && lastSegment.text.endsWith("\n")) {
    const trailingBr = document.createElement("br");
    trailingBr.dataset.editorTrailingBr = "true";
    desiredNodes.push(trailingBr);
  }

  root.replaceChildren(...desiredNodes);
  return nextHosts;
}
