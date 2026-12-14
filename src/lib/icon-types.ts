import type { ForwardRefExoticComponent, RefAttributes, SVGProps } from "react";

/** 构建期由 unplugin-icons 内联的 Lucide 线性图标组件签名（与 `~icons/lucide/*` 一致）。 */
export type IconComponent = ForwardRefExoticComponent<
  SVGProps<SVGSVGElement> & {
    size?: number | string | undefined;
    title?: string | undefined;
  } & RefAttributes<SVGSVGElement>
>;
