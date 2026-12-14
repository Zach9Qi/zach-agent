// @vitest-environment node
import { describe, expect, it } from "vitest";

import { compileLucideIcon } from "./vite-icon-compiler";

describe("vite-icon-compiler：Lucide 图标构建期编译与兜底", () => {
  it("含 <defs> 的 Lucide 图标回退 SVGR 时仍作用域化渐变 id 并保留 size 与 strokeWidth 透传", async () => {
    const svg =
      '<svg xmlns="http://www.w3.org/2000/svg" width="1em" height="1em" viewBox="0 0 24 24">' +
      '<defs><linearGradient id="g"><stop offset="0"/></linearGradient></defs>' +
      '<g fill="none" stroke="url(#g)" stroke-width="2"><path d="M1 1"/></g>' +
      "</svg>";

    const jsx = await compileLucideIcon(svg, "gradient-demo");
    expect(jsx).toContain("React.useId()");
    expect(jsx).toContain("size = 24");
    expect(jsx).toContain("strokeWidth = 2");
    expect(jsx).toContain("width={width ?? size} height={height ?? size} strokeWidth={strokeWidth}");
    expect(jsx).not.toContain('width="1em"');
    expect(jsx).not.toContain("strokeWidth={2}");
    expect(jsx).toContain('ForwardRef.displayName = "Lucide(gradient-demo)"');
  });

  it("兄弟 <g> 分组不会被错误剥除，嵌套非描边属性按 camelCase 转换", async () => {
    const svg =
      '<svg xmlns="http://www.w3.org/2000/svg" width="1em" height="1em" viewBox="0 0 24 24">' +
      '<g fill="none" stroke="currentColor" stroke-width="2"><path fill-rule="evenodd" d="M1 1"/></g>' +
      '<g fill="none" stroke="currentColor" stroke-width="2"><circle cx="2" cy="2" r="1"/></g>' +
      "</svg>";

    const jsx = await compileLucideIcon(svg, "sibling-groups");
    expect(jsx).toContain('<g><path fillRule="evenodd" d="M1 1"/></g><g><circle cx="2" cy="2" r="1"/></g>');
    expect(jsx).not.toContain("fill-rule=");
  });
});
