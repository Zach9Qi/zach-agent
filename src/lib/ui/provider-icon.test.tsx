import { render } from "@testing-library/react";
import { describe, expect, it } from "vitest";

import type { ProviderPresetId } from "@/types/ipc-provider";

import { ProviderIcon, ProviderIconTile } from "./provider-icon";

const BRAND_PRESETS = [
  "anthropic",
  "openai",
  "deepseek",
  "openrouter",
  "moonshot",
  "zhipu",
  "dashscope",
] as const satisfies readonly ProviderPresetId[];

// 近黑标识必须同时渲染亮/暗两个变体，由 src/styles.css 的 [data-logo-variant] 按主题切换。
const DARK_VARIANT_PRESETS = new Set<ProviderPresetId>(["anthropic", "openai"]);

const HARDCODED_COLOR = /#[0-9a-fA-F]{3,8}\b|rgb\(|hsl\(/;

describe("ProviderIcon 厂商标识原语", () => {
  it.each(BRAND_PRESETS)("%s 渲染构建期内联的官方 logo SVG", (preset) => {
    const { container } = render(<ProviderIcon preset={preset} size={18} />);
    const svgs = [...container.querySelectorAll(`svg[data-provider-icon="${preset}"]`)];
    expect(svgs.length).toBe(DARK_VARIANT_PRESETS.has(preset) ? 2 : 1);
    for (const svg of svgs) {
      expect(svg).toHaveAttribute("aria-hidden", "true");
      expect(svg).toHaveAttribute("width", "18");
      expect(svg).toHaveAttribute("height", "18");
      expect(svg).toHaveAttribute("viewBox");
      // 图形由 unplugin-icons 编译期内联：有真实路径，不引用外部图片或远程资源。
      expect(svg.querySelector("path")).not.toBeNull();
      expect(svg.querySelector("image")).toBeNull();
      expect(svg.innerHTML).not.toMatch(/href="https?:/);
    }
  });

  it("至少一个厂商 logo 保留品牌彩色，证明不是单色重绘", () => {
    const { container } = render(<ProviderIcon preset="deepseek" />);
    expect(container.innerHTML).toMatch(HARDCODED_COLOR);
  });

  it.each([...DARK_VARIANT_PRESETS])("%s 同时输出亮/暗变体并以 data-logo-variant 区分", (preset) => {
    const { container } = render(<ProviderIcon preset={preset} />);
    const light = container.querySelector(`svg[data-provider-icon="${preset}"][data-logo-variant="light"]`);
    const dark = container.querySelector(`svg[data-provider-icon="${preset}"][data-logo-variant="dark"]`);
    expect(light).not.toBeNull();
    expect(dark).not.toBeNull();
    // 暗色变体是官方反白版，必须带浅色填充，不能与亮色变体相同。
    expect(dark?.innerHTML).toMatch(/fill="#fff/i);
    expect(dark?.innerHTML).not.toBe(light?.innerHTML);
  });

  it("其余厂商不输出亮暗变体标记", () => {
    for (const preset of BRAND_PRESETS.filter((p) => !DARK_VARIANT_PRESETS.has(p))) {
      const { container, unmount } = render(<ProviderIcon preset={preset} />);
      expect(container.querySelector("[data-logo-variant]")).toBeNull();
      unmount();
    }
  });

  it("custom 沿用 lucide 中性线性图标，不含硬编码色值", () => {
    const { container } = render(<ProviderIcon preset="custom" size={18} />);
    const svg = container.querySelector('svg[data-provider-icon="custom"]');
    expect(svg).not.toBeNull();
    expect(svg).toHaveAttribute("aria-hidden", "true");
    expect(svg).toHaveAttribute("width", "18");
    expect(svg).toHaveClass("lucide");
    expect(svg?.outerHTML ?? "").not.toMatch(HARDCODED_COLOR);
  });

  it("ProviderIconTile 渲染语义表面容器并支持 sm/md 尺寸", () => {
    const { container, rerender } = render(<ProviderIconTile preset="openai" />);
    const tile = container.firstElementChild;
    expect(tile).toHaveAttribute("aria-hidden", "true");
    expect(tile).toHaveClass("size-8", "bg-surface-canvas", "border-hairline");
    expect(tile?.querySelector('svg[data-provider-icon="openai"]')).toHaveAttribute("width", "17");

    rerender(<ProviderIconTile preset="dashscope" size="sm" />);
    expect(container.firstElementChild).toHaveClass("size-7");
    expect(
      container.firstElementChild?.querySelector('svg[data-provider-icon="dashscope"]'),
    ).toHaveAttribute("width", "15");
  });
});
