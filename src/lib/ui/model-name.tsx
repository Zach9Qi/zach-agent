import { cn } from "@/lib/cn";

import { splitModelNameParts } from "./model-name-parts";

export interface ModelNameProps {
  model: string;
  selected?: boolean;
  className?: string;
}

// 全站模型名称统一排版原语：沿用系统无衬线 `text-ui`（13px）与 `tabular-nums`，与侧栏及控件字体和谐一致；
// 命名空间（`org/`）与 8 位日期或 `:tag` 后缀自动降级为 `text-meta text-fg-secondary`，建立清晰扫视层级。
export function ModelName({ model, selected = false, className }: ModelNameProps) {
  const { namespace, primary, suffix } = splitModelNameParts(model);
  return (
    <span
      title={model}
      className={cn(
        "min-w-0 truncate text-ui tabular-nums",
        selected ? "font-medium text-fg" : "text-fg",
        className,
      )}
    >
      {namespace && <span className="text-meta font-normal text-fg-secondary">{namespace}</span>}
      <span>{primary}</span>
      {suffix && <span className="text-meta font-normal text-fg-secondary">{suffix}</span>}
    </span>
  );
}
