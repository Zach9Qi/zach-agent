import { Server } from "lucide-react";

import { cn } from "@/lib/cn";
import type { ProviderPresetId } from "@/types/ipc-provider";

export interface ProviderIconProps {
  preset: ProviderPresetId;
  size?: number;
  className?: string;
}

const OPENAI_ANGLES = [0, 60, 120, 180, 240, 300] as const;

// 全部内置 AI 服务商与自定义网关的单色几何标识（严格使用 currentColor，零硬编码色值）。
export function ProviderIcon({ preset, size = 16, className }: ProviderIconProps) {
  switch (preset) {
    case "anthropic":
      return (
        <svg
          width={size}
          height={size}
          viewBox="0 0 24 24"
          fill="currentColor"
          aria-hidden="true"
          data-provider-icon="anthropic"
          className={cn("shrink-0", className)}
        >
          <path d="M14.1 4.5h2.45L21.2 19.5h-2.55l-4.55-15Z" />
          <path d="M7.65 4.5h2.5L14.8 19.5h-2.55l-.95-3.25H6.5l-.95 3.25H3L7.65 4.5Zm1.25 3.95-1.72 5.65h3.44L8.9 8.45Z" />
        </svg>
      );

    case "openai":
      return (
        <svg
          width={size}
          height={size}
          viewBox="0 0 24 24"
          fill="none"
          stroke="currentColor"
          strokeWidth="1.65"
          strokeLinecap="round"
          strokeLinejoin="round"
          aria-hidden="true"
          data-provider-icon="openai"
          className={cn("shrink-0", className)}
        >
          {OPENAI_ANGLES.map((angle) => (
            <path
              key={angle}
              d="M9.6 10.6V6.4a3.1 3.1 0 0 1 5.65-1.75l2.55 4.4"
              transform={`rotate(${angle} 12 12)`}
            />
          ))}
        </svg>
      );

    case "deepseek":
      return (
        <svg
          width={size}
          height={size}
          viewBox="0 0 24 24"
          fill="none"
          stroke="currentColor"
          strokeWidth="1.65"
          strokeLinecap="round"
          strokeLinejoin="round"
          aria-hidden="true"
          data-provider-icon="deepseek"
          className={cn("shrink-0", className)}
        >
          <path d="M4.2 14.5c1.5 3.1 4.7 4.8 8.3 4.8 4.4 0 7.7-2.6 8.3-6.6.2-1.4-.3-2.9-1.5-3.9-1.4-1.1-3.3-1.2-5-.5-1.1.5-2.1 1.4-2.8 2.4-.9-.7-2.2-1.5-3.7-1.6-1.4-.1-2.5.4-3.6 1.3.7 1.3 1 2.7 0 4.1Z" />
          <path d="M4.8 10.4c-.9-1.4-1.2-3.1-.5-4.4 1.2.4 2.3 1.3 3 2.5" />
          <circle cx="15.8" cy="12.2" r="0.9" fill="currentColor" stroke="none" />
        </svg>
      );

    case "openrouter":
      return (
        <svg
          width={size}
          height={size}
          viewBox="0 0 24 24"
          fill="none"
          stroke="currentColor"
          strokeWidth="1.75"
          strokeLinecap="round"
          strokeLinejoin="round"
          aria-hidden="true"
          data-provider-icon="openrouter"
          className={cn("shrink-0", className)}
        >
          <path d="M4 12h4.5c1.6 0 2.8-.9 3.9-2.2l1.6-1.9c1-1.2 2.2-1.9 3.7-1.9H20" />
          <path d="M17.5 3.8 20 6l-2.5 2.2" />
          <path d="M8.5 12c1.6 0 2.8.9 3.9 2.2l1.6 1.9c1 1.2 2.2 1.9 3.7 1.9H20" />
          <path d="M17.5 15.8 20 18l-2.5 2.2" />
        </svg>
      );

    case "moonshot":
      return (
        <svg
          width={size}
          height={size}
          viewBox="0 0 24 24"
          fill="none"
          stroke="currentColor"
          strokeWidth="1.7"
          strokeLinecap="round"
          strokeLinejoin="round"
          aria-hidden="true"
          data-provider-icon="moonshot"
          className={cn("shrink-0", className)}
        >
          <path d="M19.2 14.9A7.4 7.4 0 0 1 9.1 4.8a7.8 7.8 0 1 0 10.1 10.1Z" />
          <circle cx="17.2" cy="6.8" r="1.4" fill="currentColor" stroke="none" />
        </svg>
      );

    case "zhipu":
      return (
        <svg
          width={size}
          height={size}
          viewBox="0 0 24 24"
          fill="none"
          stroke="currentColor"
          strokeWidth="1.65"
          strokeLinecap="round"
          strokeLinejoin="round"
          aria-hidden="true"
          data-provider-icon="zhipu"
          className={cn("shrink-0", className)}
        >
          <path d="M12 2.8 19.8 7.3v9.4L12 21.2l-7.8-4.5V7.3L12 2.8Z" />
          <path d="M8.6 8.8h6.8l-6.8 6.4h6.8" />
        </svg>
      );

    case "dashscope":
      return (
        <svg
          width={size}
          height={size}
          viewBox="0 0 24 24"
          fill="none"
          stroke="currentColor"
          strokeWidth="1.75"
          strokeLinecap="round"
          strokeLinejoin="round"
          aria-hidden="true"
          data-provider-icon="dashscope"
          className={cn("shrink-0", className)}
        >
          <path d="M7.5 6.5H5a2 2 0 0 0-2 2v7a2 2 0 0 0 2 2h2.5" />
          <path d="M16.5 6.5H19a2 2 0 0 1 2 2v7a2 2 0 0 1-2 2h-2.5" />
          <path d="M8.5 12h7" />
        </svg>
      );

    case "custom":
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
