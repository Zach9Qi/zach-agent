import Server from "~icons/lucide/server";
import type { ComponentType, SVGProps } from "react";
import ClaudeLogo from "~icons/lobe-icons/claude-color";
import DeepSeekLogo from "~icons/lobe-icons/deepseek-color";
import MoonshotLogo from "~icons/lobe-icons/moonshot";
import OpenAiLogo from "~icons/lobe-icons/openai";
import OpenRouterLogo from "~icons/lobe-icons/openrouter";
import QwenLogo from "~icons/lobe-icons/qwen-color";
import ChatGlmLogo from "~icons/lobe-icons/chatglm-color";

import { cn } from "@/lib/cn";
import type { ProviderPresetId } from "@/types/ipc-provider";

export interface ProviderIconProps {
  preset: ProviderPresetId;
  size?: number;
  className?: string;
}

type BrandPreset = Exclude<ProviderPresetId, "custom">;
type LogoComponent = ComponentType<SVGProps<SVGSVGElement>>;

// 主流 AI 厂商官方 logo，构建期由 unplugin-icons 从本地 @proj-airi/lobe-icons 内联，运行时不联网。
// 全部图标已归一化至 24x24 正方视口：彩色标识自带品牌色，单色标识（OpenAI、OpenRouter、Moonshot）
// 使用 currentColor，随容器前景色自动适配亮/暗主题，无需双份 SVG。
const BRAND_LOGOS: Record<BrandPreset, LogoComponent> = {
  anthropic: ClaudeLogo,
  openai: OpenAiLogo,
  deepseek: DeepSeekLogo,
  openrouter: OpenRouterLogo,
  moonshot: MoonshotLogo,
  zhipu: ChatGlmLogo,
  dashscope: QwenLogo,
};

// 品牌彩色只用于厂商标识（docs/design/patterns.md 第 8 节）；自定义网关没有品牌，沿用 lucide 中性线性图标。
export function ProviderIcon({ preset, size = 16, className }: ProviderIconProps) {
  if (preset === "custom") {
    return (
      <Server
        size={size}
        strokeWidth={1.6}
        aria-hidden="true"
        data-provider-icon="custom"
        className={cn("shrink-0", className)}
      />
    );
  }

  const Logo = BRAND_LOGOS[preset];
  return (
    <Logo
      width={size}
      height={size}
      aria-hidden="true"
      data-provider-icon={preset}
      className={cn("shrink-0", className)}
    />
  );
}

export interface ProviderIconTileProps {
  preset: ProviderPresetId;
  size?: "sm" | "md";
  className?: string;
}

export function ProviderIconTile({ preset, size = "md", className }: ProviderIconTileProps) {
  return (
    <span
      aria-hidden="true"
      className={cn(
        "flex shrink-0 items-center justify-center rounded-sm border border-hairline bg-surface-subtle text-fg",
        size === "sm" ? "size-7" : "size-9",
        className,
      )}
    >
      <ProviderIcon preset={preset} size={size === "sm" ? 16 : 20} />
    </span>
  );
}
