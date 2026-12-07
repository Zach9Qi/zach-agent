import { Activity, AlertCircle, Check } from "lucide-react";

import { Button } from "@/lib/ui/button";

export type ModelProbeState =
  | { status: "testing" }
  | { status: "ok"; latencyMs: number }
  | { status: "error"; message: string };

export interface ModelProbeButtonProps {
  modelId: string;
  probe?: ModelProbeState | undefined;
  disabled?: boolean;
  onTest: () => void;
}

// 逐模型实际连通测试按钮（卡片列表与编辑弹窗共用）：
// 静止态展示“测试”，进行中展示中性呼吸点，成功展示“已连通 · Nms”（可复测），失败展示“连接失败”（可重试，原因展示于行下）。
export function ModelProbeButton({
  modelId,
  probe,
  disabled = false,
  onTest,
}: ModelProbeButtonProps) {
  if (probe?.status === "testing") {
    return (
      <span
        role="status"
        aria-label={`正在测试模型 ${modelId}`}
        className="inline-flex h-7 shrink-0 items-center gap-1.5 px-2 text-meta text-fg-secondary"
      >
        <span className="size-1.5 rounded-full bg-fg-secondary animate-breathe" aria-hidden />
        <span>测试中</span>
      </span>
    );
  }

  if (probe?.status === "ok") {
    return (
      <Button
        variant="plain"
        aria-label={`重新测试模型 ${modelId} 连通性（上次耗时 ${probe.latencyMs}ms）`}
        title="点击重新测试连通性"
        className="h-7 shrink-0 gap-1 px-2 text-meta text-fg"
        disabled={disabled}
        onClick={onTest}
      >
        <Check size={13} strokeWidth={1.7} aria-hidden />
        <span className="tabular-nums">已连通 · {probe.latencyMs}ms</span>
      </Button>
    );
  }

  if (probe?.status === "error") {
    return (
      <Button
        variant="plain"
        aria-label={`重试测试模型 ${modelId} 连通性`}
        title="点击重试"
        className="h-7 shrink-0 gap-1 px-2 text-meta text-danger hover:text-danger"
        disabled={disabled}
        onClick={onTest}
      >
        <AlertCircle size={13} strokeWidth={1.6} aria-hidden />
        <span>连接失败</span>
      </Button>
    );
  }

  return (
    <Button
      variant="plain"
      aria-label={`测试模型 ${modelId} 连通性`}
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
