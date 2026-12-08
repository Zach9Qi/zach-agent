import { Server } from "lucide-react";
import type { ComponentType, SVGProps } from "react";
import AnthropicLogo from "~icons/logos/anthropic-icon";
import DeepSeekLogo from "~icons/logos/deepseek-icon";
import KimiLogo from "~icons/logos/kimi-icon-clean";
import OpenAiLogo from "~icons/logos/openai-icon";
import OpenRouterLogo from "~icons/logos/openrouter-icon";
import QwenLogo from "~icons/logos/qwen-icon";
import AnthropicLogoDark from "~icons/thesvg-color/anthropic-dark";
import OpenAiLogoDark from "~icons/thesvg-color/openai-legacy-dark";
import ZhipuLogo from "~icons/thesvg-color/zhipu";

import { cn } from "@/lib/cn";
import type { ProviderPresetId } from "@/types/ipc-provider";

export interface ProviderIconProps {
  preset: ProviderPresetId;
  size?: number;
  className?: string;
}

type BrandPreset = Exclude<ProviderPresetId, "custom">;
type LogoComponent = ComponentType<SVGProps<SVGSVGElement>>;

interface BrandLogo {
  light: LogoComponent;
  // 近黑标识在暗色画布上看不清，提供官方反白变体，由 src/styles.css 的 [data-logo-variant] 按主题切换。
  dark?: LogoComponent;
}

// 厂商官方彩色 logo，构建期由 unplugin-icons 从本地 @iconify-json/* 内联，运行时不联网。
// Kimi 用 kimi-icon-clean：logos:kimi-icon 带噪点纹理，单个组件超过 600KB。
const BRAND_LOGOS: Record<BrandPreset, BrandLogo> = {
  anthropic: { light: AnthropicLogo, dark: AnthropicLogoDark },
  openai: { light: OpenAiLogo, dark: OpenAiLogoDark },
  deepseek: { light: DeepSeekLogo },
  openrouter: { light: OpenRouterLogo },
  moonshot: { light: KimiLogo },
  zhipu: { light: ZhipuLogo },
  dashscope: { light: QwenLogo },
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

  const { light: Light, dark: Dark } = BRAND_LOGOS[preset];
  const common = {
    width: size,
    height: size,
    "aria-hidden": true,
    "data-provider-icon": preset,
    className: cn("shrink-0", className),
  } as const;

  if (!Dark) return <Light {...common} />;
  return (
    <>
      <Light {...common} data-logo-variant="light" />
      <Dark {...common} data-logo-variant="dark" />
    </>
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
        "flex shrink-0 items-center justify-center rounded-sm border border-hairline bg-surface-canvas text-fg",
        size === "sm" ? "size-7" : "size-8",
        className,
      )}
    >
      <ProviderIcon preset={preset} size={size === "sm" ? 15 : 17} />
    </span>
  );
}
