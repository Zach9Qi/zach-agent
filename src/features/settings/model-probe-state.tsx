import Activity from "~icons/lucide/activity";
import AlertCircle from "~icons/lucide/alert-circle";
import Check from "~icons/lucide/check";
import RotateCw from "~icons/lucide/rotate-cw";

import { cn } from "@/lib/cn";
import { formatDuration } from "@/lib/format";
import { Button } from "@/lib/ui/button";

export type ModelProbeState =
  | { status: "queued" }
  | { status: "testing" }
  | { status: "ok"; latencyMs: number }
  | { status: "error"; message: string };

export interface ModelProbeButtonProps {
  modelId: string;
  contextLabel?: string;
  probe?: ModelProbeState | undefined;
  disabled?: boolean;
  onTest: () => void;
}

function buildProbeLabel(
  prefix: string,
  modelId: string,
  contextLabel?: string,
  suffix = "连通性",
): string {
  const target = contextLabel ? `${contextLabel} 模型 ${modelId}` : `模型 ${modelId}`;
  return contextLabel
    ? `${prefix} ${target}${suffix ? ` ${suffix}` : ""}`
    : `${prefix}${target}${suffix ? ` ${suffix}` : ""}`;
}

// 逐模型实际连通测试按钮（模型测试区与编辑弹窗共用）：
// 静止态展示“测试”，排队态展示“排队中”，进行中展示中性呼吸点，成功展示“已连通 · 耗时”（可复测），
// 失败时右侧仅保留中性“重试”按钮，错误原因仅在行下 ModelProbeErrorRow 单处展示，避免一错两显。
export function ModelProbeButton({
  modelId,
  contextLabel,
  probe,
  disabled = false,
  onTest,
}: ModelProbeButtonProps) {
  if (probe?.status === "queued") {
    return (
      <span
        role="status"
        aria-label={buildProbeLabel("排队测试", modelId, contextLabel, "")}
        className="inline-flex h-7 shrink-0 items-center px-2 text-meta text-fg-secondary"
      >
        排队中
      </span>
    );
  }

  if (probe?.status === "testing") {
    return (
      <span
        role="status"
        aria-label={buildProbeLabel("正在测试", modelId, contextLabel, "")}
        className="inline-flex h-7 shrink-0 items-center gap-1.5 px-2 text-meta text-fg-secondary"
      >
        <span className="size-1.5 rounded-full bg-accent dot-accent-halo animate-breathe" aria-hidden />
        <span>测试中</span>
      </span>
    );
  }

  if (probe?.status === "ok") {
    const latencyLabel = formatDuration(probe.latencyMs);
    return (
      <Button
        variant="plain"
        aria-label={`${buildProbeLabel("重新测试", modelId, contextLabel)}（上次耗时 ${latencyLabel}）`}
        title="点击重新测试连通性"
        className="h-7 shrink-0 gap-1 px-2 text-meta text-success hover:text-success"
        disabled={disabled}
        onClick={onTest}
      >
        <Check size={13} strokeWidth={1.8} aria-hidden />
        <span className="tabular-nums">已连通 · {latencyLabel}</span>
      </Button>
    );
  }

  if (probe?.status === "error") {
    return (
      <Button
        variant="plain"
        aria-label={buildProbeLabel("重试测试", modelId, contextLabel)}
        title="重试连通性测试"
        className="h-7 shrink-0 gap-1 px-2 text-meta text-fg-secondary hover:text-fg"
        disabled={disabled}
        onClick={onTest}
      >
        <RotateCw size={12} strokeWidth={1.6} aria-hidden />
        <span>重试</span>
      </Button>
    );
  }

  return (
    <Button
      variant="plain"
      aria-label={buildProbeLabel("测试", modelId, contextLabel)}
      title="测试实际连通性"
      className="h-7 shrink-0 gap-1 px-2 text-meta text-fg-secondary hover:text-fg"
      disabled={disabled}
      onClick={onTest}
    >
      <Activity size={13} strokeWidth={1.6} aria-hidden />
      <span>测试</span>
    </Button>
  );
}

export interface ModelProbeErrorRowProps {
  message: string;
  indentClass?: string;
}

export function ModelProbeErrorRow({
  message,
  indentClass = "pl-8.5",
}: ModelProbeErrorRowProps) {
  return (
    <div
      role="alert"
      className={cn(
        "flex items-start gap-1.5 px-3 pb-2 text-meta break-words text-danger",
        indentClass,
      )}
    >
      <AlertCircle size={12} strokeWidth={1.6} aria-hidden className="mt-0.5 shrink-0" />
      <span className="min-w-0 flex-1">{message}</span>
    </div>
  );
}
