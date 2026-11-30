import { clsx, type ClassValue } from "clsx";
import { extendTailwindMerge } from "tailwind-merge";

// 字号与颜色共用 text- 前缀，tailwind-merge 默认把认不出的 text-* 当颜色，
// 不登记语义字号名，text-ui 会被 text-fg-secondary 当成同类覆盖掉。名单与 src/styles.css 的 @theme 一致。
const twMerge = extendTailwindMerge({
  extend: {
    theme: {
      text: ["title", "heading", "body", "ui", "code", "meta"],
      shadow: ["composer", "popover"],
    },
  },
});

// 合并条件类名，并让后出现的 Tailwind 工具类覆盖先出现的同类（如 px-2 覆盖 px-4）。
export function cn(...inputs: ClassValue[]): string {
  return twMerge(clsx(inputs));
}
