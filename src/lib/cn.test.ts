// @vitest-environment node
import { describe, expect, it } from "vitest";

import { cn } from "./cn";

// 字号与颜色共用 text- 前缀。tailwind-merge 默认把认不出的 text-* 当颜色，
// 不教它语义字号名，text-ui 会被后面的 text-fg-secondary 当成同类覆盖掉。
describe("cn 合并语义类名", () => {
  it("语义字号与语义颜色同时保留", () => {
    expect(cn("text-ui", "text-fg-secondary")).toBe("text-ui text-fg-secondary");
    expect(cn("text-meta font-medium", "text-danger")).toBe("text-meta font-medium text-danger");
  });

  it("后出现的语义字号覆盖先出现的语义字号", () => {
    expect(cn("text-ui", "text-title")).toBe("text-title");
  });

  it("后出现的语义颜色覆盖先出现的语义颜色", () => {
    expect(cn("text-fg-secondary", "hover:text-fg", "text-danger")).toBe("hover:text-fg text-danger");
  });

  it("语义阴影、圆角档位按同类合并", () => {
    expect(cn("shadow-composer", "shadow-popover")).toBe("shadow-popover");
    expect(cn("rounded-sm", "rounded-none")).toBe("rounded-none");
  });
});
