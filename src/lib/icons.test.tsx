import { render } from "@testing-library/react";
import { createRef } from "react";
import { describe, expect, it } from "vitest";
import Blocks from "~icons/lucide/blocks";
import SearchLarge from "~icons/lucide/search-large";
import Square from "~icons/lucide/square";
import Star from "~icons/lucide/star";

describe("compileLucideIcon 构建期内联 Lucide 图标", () => {
  it("支持 size、width/height、strokeWidth 根级提升、非描边图标且不向子元素残留 stroke-width 或 fill=none", () => {
    const svgRef = createRef<SVGSVGElement>();
    const { container } = render(
      <>
        <Blocks ref={svgRef} size={16} strokeWidth={1.6} title="组件块" aria-hidden />
        <Square size={12} strokeWidth={1.6} className="fill-current" aria-hidden />
        <Star width={18} height={20} aria-hidden />
        <SearchLarge size={16} aria-hidden />
      </>,
    );

    const svgs = [...container.querySelectorAll("svg")];
    expect(svgs).toHaveLength(4);

    const [blocksSvg, squareSvg, starSvg, searchLargeSvg] = svgs;
    expect(svgRef.current).toBe(blocksSvg);
    expect(blocksSvg?.getAttribute("width")).toBe("16");
    expect(blocksSvg?.getAttribute("height")).toBe("16");
    expect(blocksSvg?.getAttribute("size")).toBeNull();
    expect(blocksSvg?.getAttribute("stroke-width")).toBe("1.6");
    expect(blocksSvg?.getAttribute("fill")).toBe("none");
    expect(blocksSvg?.getAttribute("stroke")).toBe("currentColor");
    expect(blocksSvg?.querySelector("title")?.textContent).toBe("组件块");
    // 原 Iconify <g> 包裹层已被剥除，且子图元不带覆盖根 <svg> 的 stroke-width / fill="none"
    expect(blocksSvg?.querySelector("g")).toBeNull();
    expect(blocksSvg?.querySelector("[stroke-width]")).toBeNull();
    expect(blocksSvg?.querySelector('[fill="none"]')).toBeNull();

    // className="fill-current" 场景下子图元不得残留 fill="none"
    expect(squareSvg?.getAttribute("width")).toBe("12");
    expect(squareSvg?.getAttribute("stroke-width")).toBe("1.6");
    expect(squareSvg?.querySelector('[fill="none"]')).toBeNull();

    // 显式 width/height 优先于默认 size，省略 strokeWidth 时回退 2
    expect(starSvg?.getAttribute("width")).toBe("18");
    expect(starSvg?.getAttribute("height")).toBe("20");
    expect(starSvg?.getAttribute("stroke-width")).toBe("2");

    // 非描边填充型 Lucide 图标（search-large）仍支持 size，且不误加根级 stroke="currentColor"
    expect(searchLargeSvg?.getAttribute("width")).toBe("16");
    expect(searchLargeSvg?.getAttribute("height")).toBe("16");
    expect(searchLargeSvg?.getAttribute("size")).toBeNull();
    expect(searchLargeSvg?.getAttribute("stroke")).toBeNull();
    expect(searchLargeSvg?.querySelector('path[fill="currentColor"]')).not.toBeNull();
  });
});
