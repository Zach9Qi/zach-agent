import Eye from "~icons/lucide/eye";
import Terminal from "~icons/lucide/terminal";
import { useState } from "react";

import type { RightPaneModuleId } from "@/types/ui-navigation";

export interface RightPanePreviewRect {
  x: number;
  y: number;
  width: number;
  height: number;
}

export interface RightPanePreviewContentProps {
  moduleId: RightPaneModuleId;
  active: boolean;
  viewportRect: RightPanePreviewRect | null;
}

const MODULE_META: Record<RightPaneModuleId, { title: string; inputLabel: string }> = {
  terminal: {
    title: "内置终端开发态预览",
    inputLabel: "终端保活校验输入",
  },
  browser: {
    title: "内置浏览器开发态预览",
    inputLabel: "浏览器保活校验输入",
  },
  preview: {
    title: "内容预览开发态面板",
    inputLabel: "预览保活校验输入",
  },
};

// 仅开发态与 E2E 验收使用的右栏预览内容（不进生产包，严禁反向依赖 features/services/app）。
export function RightPanePreviewContent({
  moduleId,
  active,
  viewportRect,
}: RightPanePreviewContentProps) {
  const [note, setNote] = useState("");
  const meta = MODULE_META[moduleId];
  const Icon = moduleId === "terminal" ? Terminal : Eye;
  const rectText = viewportRect
    ? `${viewportRect.width} × ${viewportRect.height}`
    : "已挂起";

  return (
    <div
      data-right-pane-preview={moduleId}
      data-preview-active={String(active)}
      data-preview-rect={viewportRect ? `${viewportRect.width}x${viewportRect.height}` : "suspended"}
      className="flex min-h-0 flex-1 flex-col gap-3 bg-surface-canvas p-4 text-fg"
    >
      <div className="flex items-center justify-between gap-2 rounded-sm border border-hairline bg-surface-subtle px-3 py-2">
        <span className="inline-flex min-w-0 items-center gap-2 text-ui font-medium text-fg">
          <Icon size={14} strokeWidth={1.6} aria-hidden className="shrink-0 text-fg-secondary" />
          <span className="truncate">{meta.title}</span>
        </span>
        <span className="shrink-0 font-mono text-meta text-fg-secondary tabular-nums">
          {rectText}
        </span>
      </div>
      <div className="flex flex-col gap-1.5">
        <label
          htmlFor={`right-pane-preview-input-${moduleId}`}
          className="text-meta font-medium text-fg-secondary"
        >
          {meta.inputLabel}
        </label>
        <input
          id={`right-pane-preview-input-${moduleId}`}
          type="text"
          value={note}
          onChange={(event) => setNote(event.target.value)}
          placeholder="输入内容以验证切设置页或切模块期间保持挂载"
          className="h-8 w-full rounded-sm border border-border-strong bg-surface-canvas px-2.5 text-ui text-fg placeholder:text-fg-tertiary focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-accent"
        />
      </div>
    </div>
  );
}
