import { render } from "@testing-library/react";
import { describe, expect, it } from "vitest";

import type { ProviderPresetId } from "@/types/ipc-provider";

import { ProviderIcon, ProviderIconTile } from "./provider-icon";

const ALL_PRESETS: readonly ProviderPresetId[] = [
  "anthropic",
  "openai",
  "deepseek",
  "openrouter",
  "moonshot",
  "zhipu",
  "dashscope",
  "custom",
];

describe("ProviderIcon 厂商单色图标原语", () => {
  it.each(ALL_PRESETS)("为 %s 渲染带 aria-hidden 且不含硬编码色值的 SVG", (preset) => {
    const { container } = render(<ProviderIcon preset={preset} size={18} />);
    const svg = container.querySelector(`svg[data-provider-icon="${preset}"]`);
    expect(svg).not.toBeNull();
    expect(svg).toHaveAttribute("aria-hidden", "true");
    expect(svg).toHaveAttribute("width", "18");
    expect(svg).toHaveAttribute("height", "18");
    const html = svg?.outerHTML ?? "";
    expect(html).not.toMatch(/#[0-9a-fA-F]{3,8}|rgb\(|hsl\(/);
  });

  it("ProviderIconTile 渲染语义表面容器并支持 sm/md 尺寸", () => {
    const { container, rerender } = render(<ProviderIconTile preset="openai" />);
    const tile = container.firstElementChild;
    expect(tile).toHaveAttribute("aria-hidden", "true");
    expect(tile).toHaveClass("size-8", "bg-surface-canvas", "border-hairline");
    expect(tile?.querySelector('svg[data-provider-icon="openai"]')).not.toBeNull();

    rerender(<ProviderIconTile preset="dashscope" size="sm" />);
    expect(container.firstElementChild).toHaveClass("size-7");
    expect(
      container.firstElementChild?.querySelector('svg[data-provider-icon="dashscope"]'),
    ).not.toBeNull();
  });
});
