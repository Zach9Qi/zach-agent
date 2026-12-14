import { describe, expect, it } from "vitest";

import {
  getEditorSelection,
  parseEditorDom,
  reconcileEditorDom,
  setEditorSelection,
} from "./composer-editor-dom";

describe("composer-editor-dom 非规范节点折叠、哨兵 <br> 清理与选区往返", () => {
  it("识别并规范化浏览器插入的 div 块节点与空态残留哨兵 <br>", () => {
    const root = document.createElement("div");
    document.body.appendChild(root);
    try {
      // 1. 浏览器原生块节点 <div>a</div><div>b</div> 必须标记 hasNonCanonicalDom 以便立即折叠
      root.innerHTML = "<div>a</div><div>b</div>";
      const parsedBlocks = parseEditorDom(root);
      expect(parsedBlocks.segments).toEqual([{ kind: "text", text: "a\nb" }]);
      expect(parsedBlocks.hasNonCanonicalDom).toBe(true);

      reconcileEditorDom(root, parsedBlocks.segments, []);
      expect(parseEditorDom(root).hasNonCanonicalDom).toBe(false);
      setEditorSelection(root, 1);
      expect(getEditorSelection(root)).toEqual({ start: 1, end: 1 });

      // 2. Shift+Enter 尾随换行产生合法哨兵 <br> 时视为规范态；全删仅剩哨兵 <br> 时标记非规范以清理
      reconcileEditorDom(root, [{ kind: "text", text: "a\n" }], []);
      expect(parseEditorDom(root).hasNonCanonicalDom).toBe(false);

      const trailingBr = document.createElement("br");
      trailingBr.dataset.editorTrailingBr = "true";
      root.replaceChildren(trailingBr);
      const orphan = parseEditorDom(root);
      expect(orphan.segments).toEqual([]);
      expect(orphan.hasNonCanonicalDom).toBe(true);
    } finally {
      root.remove();
    }
  });
});
