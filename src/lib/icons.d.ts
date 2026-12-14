declare module "~icons/lucide/*" {
  import type { ForwardRefExoticComponent, RefAttributes, SVGProps } from "react";

  const component: ForwardRefExoticComponent<
    SVGProps<SVGSVGElement> & {
      size?: number | string | undefined;
      title?: string | undefined;
    } & RefAttributes<SVGSVGElement>
  >;
  export default component;
}

declare module "virtual:icons/lucide/*" {
  import type { ForwardRefExoticComponent, RefAttributes, SVGProps } from "react";

  const component: ForwardRefExoticComponent<
    SVGProps<SVGSVGElement> & {
      size?: number | string | undefined;
      title?: string | undefined;
    } & RefAttributes<SVGSVGElement>
  >;
  export default component;
}
