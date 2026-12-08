import type { InputHTMLAttributes, ReactNode, Ref } from "react";

import { cn } from "@/lib/cn";

import { CONTROL_WIDTH_CLASS, type ControlWidth } from "./control-width";

export interface TextFieldProps
  extends Omit<InputHTMLAttributes<HTMLInputElement>, "className" | "style" | "size" | "width"> {
  ref?: Ref<HTMLInputElement>;
  width?: ControlWidth;
  // 模型 ID、路径模式等等宽标识用 mono，字号降为 text-meta 与等宽字体视觉对齐。
  mono?: boolean;
}

// 统一单行文本输入原语：设置行、对话框表单共用同一外观与宽度档位，不收 className。
export function TextField({ width = "field", mono = false, type = "text", ...props }: TextFieldProps) {
  return (
    <input
      {...props}
      type={type}
      data-control-width={width}
      className={cn(
        "h-8 rounded-sm border border-border-strong bg-surface-canvas px-2.5 text-fg placeholder:text-fg-tertiary transition-colors duration-140 ease-apple focus-visible:border-accent focus-visible:ring-1 focus-visible:ring-accent focus-visible:outline-none disabled:pointer-events-none disabled:opacity-50",
        CONTROL_WIDTH_CLASS[width],
        mono ? "font-mono text-meta" : "text-ui",
        props.inputMode === "numeric" && "tabular-nums",
      )}
    />
  );
}

// 输入框 + 按钮的组合控件：整体占一个 field 宽度，与同组单独的输入框、Select 宽度一致。
// 内部输入框用 width="fill"，按钮需带 shrink-0。
export function FieldCluster({ children }: { children: ReactNode }) {
  return (
    <div
      data-control-width="field"
      className={cn("flex items-center gap-1.5", CONTROL_WIDTH_CLASS.field)}
    >
      {children}
    </div>
  );
}
