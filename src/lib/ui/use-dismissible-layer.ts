// 轻浮层（Select / Popover）共享关闭 Hook：统一处理外部 pointerdown 与 Escape 键关闭。
// 以内部 ref 持有最新回调与容器引用列表，避免调用方内联 refs 数组或回调导致每次渲染重绑全局监听。

import { useEffect, useLayoutEffect, useRef, type RefObject } from "react";

export type DismissReason = "outside" | "escape";

export interface UseDismissibleLayerOptions {
  open: boolean;
  /** 属于当前浮层内部的元素引用列表（支持触发器 + Portal 弹层）；点击所有已挂载节点之外时触发 outside。 */
  refs: readonly RefObject<Node | null>[];
  onDismiss: (reason: DismissReason) => void;
  /** 是否在捕获阶段消费 Escape（默认 true，先于弹窗冒泡与全局停止快捷键拦截）。 */
  captureEscape?: boolean;
}

function isHiddenOrInert(node: Node): boolean {
  let el: Element | null = node instanceof Element ? node : node.parentElement;
  while (el) {
    if (el.hasAttribute("hidden") || el.hasAttribute("inert")) return true;
    el = el.parentElement;
  }
  return false;
}

export function useDismissibleLayer({
  open,
  refs,
  onDismiss,
  captureEscape = true,
}: UseDismissibleLayerOptions): void {
  const latestRef = useRef({ refs, onDismiss });

  useLayoutEffect(() => {
    latestRef.current = { refs, onDismiss };
  });

  useEffect(() => {
    if (!open) return;

    const getMountedNodes = (): Node[] =>
      latestRef.current.refs
        .map((ref) => ref.current)
        .filter((node): node is Node => node !== null);

    const handlePointerDown = (event: PointerEvent) => {
      const target = event.target;
      if (!(target instanceof Node)) return;
      const mounted = getMountedNodes();
      if (mounted.length === 0 || mounted.every(isHiddenOrInert)) return;
      if (mounted.some((node) => node.contains(target))) return;
      latestRef.current.onDismiss("outside");
    };

    const handleKeyDown = (event: KeyboardEvent) => {
      if (event.key !== "Escape") return;
      if (event.defaultPrevented || event.isComposing) return;
      const mounted = getMountedNodes();
      // 所在子树因切页保活或模块切换处于 hidden / inert 时，绝不吞掉前台视图的 Escape（T-087）。
      if (mounted.length > 0 && mounted.every(isHiddenOrInert)) return;
      event.preventDefault();
      event.stopPropagation();
      latestRef.current.onDismiss("escape");
    };

    window.addEventListener("pointerdown", handlePointerDown);
    window.addEventListener("keydown", handleKeyDown, captureEscape);
    return () => {
      window.removeEventListener("pointerdown", handlePointerDown);
      window.removeEventListener("keydown", handleKeyDown, captureEscape);
    };
  }, [open, captureEscape]);
}
