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

// 彩色品牌标识自带官方品牌色；单色标识（OpenAI、OpenRouter、Moonshot）使用 currentColor 随主题自适应。
const COLOR_BRAND_PRESETS = new Set<ProviderPresetId>([
  "anthropic",
  "deepseek",
  "zhipu",
  "dashscope",
]);
const MONO_BRAND_PRESETS = BRAND_PRESETS.filter((preset) => !COLOR_BRAND_PRESETS.has(preset));

const HARDCODED_COLOR = /#[0-9a-fA-F]{3,8}\b|rgb\(|hsl\(/;

describe("ProviderIcon 厂商标识原语", () => {
  it.each(BRAND_PRESETS)("%s 渲染单一构建期内联的 24x24 官方 logo SVG", (preset) => {
    const { container } = render(<ProviderIcon preset={preset} size={18} />);
    const svgs = [...container.querySelectorAll(`svg[data-provider-icon="${preset}"]`)];
    expect(svgs).toHaveLength(1);
    const svg = svgs[0];
    expect(svg).toHaveAttribute("aria-hidden", "true");
    expect(svg).toHaveAttribute("width", "18");
    expect(svg).toHaveAttribute("height", "18");
    expect(svg).toHaveAttribute("viewBox", "0 0 24 24");
    // 图形由 unplugin-icons 编译期内联：有真实路径，不引用外部图片或远程资源。
    expect(svg?.querySelector("path")).not.toBeNull();
    expect(svg?.querySelector("image")).toBeNull();
    expect(svg?.innerHTML).not.toMatch(/href="https?:/);
  });

  it("Anthropic 使用 Claude 官方橙色标识，其余彩色品牌同样保留官方色值", () => {
    const { container: antContainer } = render(<ProviderIcon preset="anthropic" />);
    expect(antContainer.innerHTML).toMatch(/#d97757/i);

    for (const preset of COLOR_BRAND_PRESETS) {
      const { container, unmount } = render(<ProviderIcon preset={preset} />);
      expect(container.innerHTML).toMatch(HARDCODED_COLOR);
      unmount();
    }
  });

  it.each(MONO_BRAND_PRESETS)("%s 使用 currentColor 自动适配亮/暗主题，不含硬编码色值", (preset) => {
    const { container } = render(<ProviderIcon preset={preset} />);
    const svg = container.querySelector(`svg[data-provider-icon="${preset}"]`);
    expect(svg?.innerHTML).toContain('fill="currentColor"');
    expect(svg?.innerHTML).not.toMatch(HARDCODED_COLOR);
  });

  it("含 linearGradient 的彩色 logo 多实例渲染时各自隔离渐变 id，避免隐藏副本导致不可见", () => {
    const { container } = render(
      <>
        <ProviderIcon preset="dashscope" />
        <ProviderIcon preset="dashscope" />
        <ProviderIcon preset="zhipu" />
        <ProviderIcon preset="zhipu" />
      </>,
    );
    const gradients = [...container.querySelectorAll("linearGradient[id]")];
    expect(gradients).toHaveLength(4);
    const ids = gradients.map((el) => el.getAttribute("id"));
    expect(new Set(ids).size).toBe(4);
    for (const id of ids) {
      expect(container.querySelector(`[fill="url(#${CSS.escape(id ?? "")})"]`)).not.toBeNull();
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

  it("ProviderIconTile 渲染抬升语义表面容器并支持 sm/md 尺寸", () => {
    const { container, rerender } = render(<ProviderIconTile preset="openai" />);
    const tile = container.firstElementChild;
    expect(tile).toHaveAttribute("aria-hidden", "true");
    expect(tile).toHaveClass("size-9", "bg-surface-raised", "border-hairline");
    expect(tile?.querySelector('svg[data-provider-icon="openai"]')).toHaveAttribute("width", "20");

    rerender(<ProviderIconTile preset="dashscope" size="sm" />);
    expect(container.firstElementChild).toHaveClass("size-7");
    expect(
      container.firstElementChild?.querySelector('svg[data-provider-icon="dashscope"]'),
    ).toHaveAttribute("width", "16");
  });
});
