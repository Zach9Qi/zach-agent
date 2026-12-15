import Check from "~icons/lucide/check";
import ChevronRight from "~icons/lucide/chevron-right";
import CircleAlert from "~icons/lucide/circle-alert";
import Copy from "~icons/lucide/copy";
import Info from "~icons/lucide/info";
import TriangleAlert from "~icons/lucide/triangle-alert";
import { useEffect, useId, useMemo, useState } from "react";

import { cn } from "@/lib/cn";
import { Button } from "@/lib/ui/button";
import { Collapse } from "@/lib/ui/collapse";
import { Dialog } from "@/lib/ui/dialog";
import { useCopyFeedback } from "@/lib/ui/use-copy-feedback";
import { normalizeIpcError } from "@/services/ipc-error";
import { getEffectivePromptPreview } from "@/services/prompts";
import type { IpcError } from "@/types/ipc-common";
import type {
  EffectivePromptPreviewDto,
  GetEffectivePromptPreviewInput,
  PromptDiagnosticSeverity,
  PromptSegmentKind,
} from "@/types/ipc-prompts";

import { APPROVAL_MODE_META } from "../composer/approval-mode-options";
import {
  buildEffectivePromptPreviewInput,
  type PromptPreviewTarget,
} from "../state/preset-helpers";
import { formatTokenCount } from "../timeline/step-format";
import {
  buildPromptBreakdownItems,
  formatPromptBytes,
  formatPromptLayerLabel,
  formatPromptScopeLabel,
  formatPromptSegmentTitle,
} from "./prompt-preview-helpers";

export interface EffectivePromptDialogProps {
  open: boolean;
  isDesktop: boolean;
  previewTarget?: PromptPreviewTarget;
  onClose: () => void;
  loadPreview?: (input: GetEffectivePromptPreviewInput) => Promise<EffectivePromptPreviewDto>;
}

const DIAGNOSTIC_CONTAINER_CLASS: Record<PromptDiagnosticSeverity, string> = {
  info: "bg-surface-subtle text-fg",
  warning: "bg-warning-soft text-warning",
  error: "bg-danger-soft text-danger",
};

function DiagnosticIcon({ severity }: { severity: PromptDiagnosticSeverity }) {
  if (severity === "error") {
    return <CircleAlert size={14} strokeWidth={1.6} aria-hidden className="mt-0.5 shrink-0" />;
  }
  if (severity === "warning") {
    return <TriangleAlert size={14} strokeWidth={1.6} aria-hidden className="mt-0.5 shrink-0" />;
  }
  return (
    <Info
      size={14}
      strokeWidth={1.6}
      aria-hidden
      className="mt-0.5 shrink-0 text-fg-secondary"
    />
  );
}

function SegmentCopyButton({ text, label }: { text: string; label: string }) {
  const { copied, copy } = useCopyFeedback();
  return (
    <Button
      variant="plain"
      size="xs"
      aria-label={copied ? `已复制${label}` : `复制${label}`}
      onClick={() => void copy(text)}
    >
      {copied ? (
        <Check size={12} strokeWidth={1.8} aria-hidden className="text-accent" />
      ) : (
        <Copy size={12} strokeWidth={1.6} aria-hidden />
      )}
      <span>{copied ? "已复制" : "复制"}</span>
    </Button>
  );
}

interface PreviewLoadOutcome {
  readonly key: string;
  readonly preview: EffectivePromptPreviewDto | null;
  readonly error: IpcError | null;
}

/**
 * 生效系统提示词与编译诊断只读检视对话框（ADR-0032 第 5 节 / ADR-0033 第 1 节）：
 * 仅在打开时按需调用 `getEffectivePromptPreview`，依次展示概览与系统前缀按层估算分布、
 * 来源文件清单、双段不可变系统前缀折叠视图、轮次运行时上下文只读区与结构化诊断告警。
 */
export function EffectivePromptDialog({
  open,
  isDesktop,
  previewTarget,
  onClose,
  loadPreview = getEffectivePromptPreview,
}: EffectivePromptDialogProps) {
  const baseId = useId();
  const [outcome, setOutcome] = useState<PreviewLoadOutcome | null>(null);
  const [reloadNonce, setReloadToken] = useState(0);
  const [expandedSegments, setExpandedSegments] = useState<Record<PromptSegmentKind, boolean>>({
    static: true,
    session: false,
  });
  const [turnContextExpanded, setTurnContextExpanded] = useState(true);

  const targetSessionId = previewTarget?.sessionId ?? null;
  const targetPresetId = previewTarget?.presetId ?? null;
  const targetWorkspaceRoot = previewTarget?.workspaceRoot ?? null;
  const targetApprovalMode = previewTarget?.approvalMode ?? null;

  const requestInput = useMemo(
    () =>
      buildEffectivePromptPreviewInput({
        sessionId: targetSessionId,
        presetId: targetPresetId,
        workspaceRoot: targetWorkspaceRoot,
        approvalMode: targetApprovalMode,
      }),
    [targetApprovalMode, targetPresetId, targetSessionId, targetWorkspaceRoot],
  );

  const currentRequestKey = useMemo(
    () => (open && isDesktop ? `${reloadNonce}:${JSON.stringify(requestInput)}` : null),
    [isDesktop, open, reloadNonce, requestInput],
  );

  useEffect(() => {
    if (currentRequestKey === null) return;
    let cancelled = false;
    loadPreview(requestInput).then(
      (result) => {
        if (cancelled) return;
        setOutcome({ key: currentRequestKey, preview: result, error: null });
      },
      (err: unknown) => {
        if (cancelled) return;
        setOutcome({ key: currentRequestKey, preview: null, error: normalizeIpcError(err) });
      },
    );
    return () => {
      cancelled = true;
    };
  }, [currentRequestKey, loadPreview, requestInput]);

  if (!open) return null;

  const settled = outcome !== null && outcome.key === currentRequestKey;
  const loading = currentRequestKey !== null && !settled;
  const preview = settled ? outcome.preview : null;
  const error = settled ? outcome.error : null;

  function toggleSegment(kind: PromptSegmentKind) {
    setExpandedSegments((prev) => ({ ...prev, [kind]: !prev[kind] }));
  }

  const breakdownItems = preview ? buildPromptBreakdownItems(preview.breakdown) : [];

  return (
    <Dialog
      open
      size="lg"
      title="生效提示词与诊断"
      onClose={onClose}
      footer={
        <div className="flex justify-end">
          <Button variant="outline" size="md" onClick={onClose}>
            关闭
          </Button>
        </div>
      }
    >
      {!isDesktop ? (
        <p
          role="status"
          className="rounded-sm bg-surface-subtle px-3 py-2.5 text-ui text-fg-secondary"
        >
          当前为浏览器预览模式，查看生效提示词与诊断仅在桌面应用中可用。
        </p>
      ) : loading ? (
        <p role="status" className="py-6 text-center text-ui text-fg-secondary">
          正在读取生效提示词与诊断…
        </p>
      ) : error ? (
        <div
          role="alert"
          className="space-y-3 rounded-sm bg-danger-soft px-3 py-3 text-ui text-danger"
        >
          <p className="break-words">{error.message}</p>
          <Button
            variant="outline"
            size="md"
            onClick={() => setReloadToken((n) => n + 1)}
          >
            重试
          </Button>
        </div>
      ) : preview ? (
        <div className="space-y-4 text-ui text-fg">
          <section aria-label="提示词编译概览" className="space-y-3">
            <dl className="grid grid-cols-1 gap-x-4 gap-y-2 rounded-sm border border-hairline bg-surface-subtle px-3 py-2.5 text-meta sm:grid-cols-2">
              <div className="min-w-0">
                <dt className="text-fg-secondary">生效预设</dt>
                <dd className="mt-0.5 font-medium text-fg break-words">
                  {preview.effectivePreset
                    ? preview.effectivePreset.name
                    : preview.requestedPresetId
                      ? `${preview.requestedPresetId}（缺失，已降级为通用）`
                      : "通用（L0 内核）"}
                </dd>
              </div>
              <div className="min-w-0">
                <dt className="text-fg-secondary">权限模式与日期</dt>
                <dd className="mt-0.5 text-fg tabular-nums">
                  {APPROVAL_MODE_META[preview.approvalMode].label} · {preview.localDate}
                </dd>
              </div>
              <div className="min-w-0 sm:col-span-2">
                <dt className="text-fg-secondary">工作区与指令边界</dt>
                <dd className="mt-0.5 font-mono text-fg break-all">
                  {preview.workspaceRoot
                    ? `${preview.workspaceRoot}（${preview.workspaceTrusted ? "已信任" : "未信任，未加载 L2 规则"}${preview.workspaceTrusted ? (preview.externalInstructionsEnabled ? " · 已启用外置指令" : " · 已关闭外置指令") : ""}）`
                    : "未绑定工作区"}
                </dd>
              </div>
              <div className="min-w-0">
                <dt className="text-fg-secondary">缓存路由键</dt>
                <dd className="mt-0.5 truncate font-mono text-fg" title={preview.cacheKey}>
                  {preview.cacheKey}
                </dd>
              </div>
              <div className="min-w-0">
                <dt className="text-fg-secondary">可用工具集</dt>
                <dd
                  className="mt-0.5 text-fg tabular-nums"
                  title={
                    preview.effectiveTools.length > 0
                      ? preview.effectiveTools.join(", ")
                      : "无可用工具"
                  }
                >
                  {preview.effectiveTools.length} 项
                </dd>
              </div>
            </dl>

            <div>
              <div className="flex items-baseline justify-between gap-2 text-meta">
                <h3 className="font-medium text-fg-secondary">按层估算 Token 分布（系统前缀）</h3>
                <span className="font-medium text-fg tabular-nums">
                  合计 {formatTokenCount(preview.breakdown.totalTokens)} tokens
                </span>
              </div>
              <dl className="mt-1.5 grid grid-cols-2 gap-x-4 gap-y-1 text-meta tabular-nums sm:grid-cols-3">
                {breakdownItems.map((item) => (
                  <div
                    key={item.key}
                    className="flex items-baseline justify-between gap-2 rounded-xs bg-surface-subtle px-2 py-1"
                  >
                    <dt className="text-fg-secondary">{item.label}</dt>
                    <dd className="font-medium text-fg">{formatTokenCount(item.tokens)}</dd>
                  </div>
                ))}
              </dl>
            </div>
          </section>

          <section aria-label="来源文件清单" className="border-t border-hairline pt-3">
            <h3 className="text-meta font-medium text-fg-secondary">
              来源文件清单（{preview.sources.length}）
            </h3>
            {preview.sources.length === 0 ? (
              <p className="mt-1.5 text-meta text-fg-secondary">无额外来源文件</p>
            ) : (
              <ul className="mt-1.5 divide-y divide-hairline rounded-sm border border-hairline bg-surface-subtle text-meta">
                {preview.sources.map((src, idx) => (
                  <li
                    key={`${src.layer}:${src.sourcePath}:${idx}`}
                    className="flex flex-wrap items-baseline justify-between gap-x-3 gap-y-0.5 px-3 py-1.5"
                  >
                    <div className="flex min-w-0 flex-1 items-baseline gap-2">
                      <span className="shrink-0 font-medium text-fg">
                        {formatPromptLayerLabel(src.layer)}
                      </span>
                      <span className="shrink-0 text-fg-secondary">
                        {formatPromptScopeLabel(src.scope)}
                      </span>
                      <code className="min-w-0 flex-1 font-mono text-fg-secondary break-all">
                        {src.sourcePath}
                      </code>
                    </div>
                    <span className="shrink-0 tabular-nums text-fg-secondary">
                      {formatPromptBytes(src.keptBytes)}
                      {src.truncated && (
                        <span className="ml-1.5 text-warning">
                          已截断（原 {formatPromptBytes(src.originalBytes)}）
                        </span>
                      )}
                    </span>
                  </li>
                ))}
              </ul>
            )}
          </section>

          <section aria-label="双段不可变系统前缀" className="border-t border-hairline pt-3">
            <h3 className="text-meta font-medium text-fg-secondary">
              双段不可变系统前缀
            </h3>
            <div className="mt-1.5 space-y-2">
              {preview.segments.map((seg) => {
                const segTitle = formatPromptSegmentTitle(seg.kind);
                const expanded = expandedSegments[seg.kind];
                const panelId = `${baseId}-seg-${seg.kind}`;
                const hasText = seg.text.trim() !== "";
                return (
                  <div
                    key={seg.kind}
                    className="rounded-sm border border-hairline bg-surface-subtle"
                  >
                    <button
                      type="button"
                      aria-expanded={expanded}
                      aria-controls={panelId}
                      onClick={() => toggleSegment(seg.kind)}
                      className="flex w-full items-center justify-between gap-2 px-3 py-2 text-left text-ui transition-colors duration-140 ease-apple hover:bg-fill-hover focus-visible:ring-2 focus-visible:ring-accent focus-visible:outline-none"
                    >
                      <span className="flex min-w-0 items-center gap-1.5 font-medium text-fg">
                        <ChevronRight
                          size={14}
                          strokeWidth={1.6}
                          aria-hidden
                          className={cn(
                            "shrink-0 text-fg-secondary transition-transform duration-140 ease-apple",
                            expanded && "rotate-90",
                          )}
                        />
                        <span>{segTitle}</span>
                      </span>
                      <span className="shrink-0 text-meta text-fg-secondary tabular-nums">
                        {seg.blockCount} 块 · {formatTokenCount(seg.estimatedTokens)} tokens
                      </span>
                    </button>

                    <Collapse open={expanded} id={panelId}>
                      <div className="border-t border-hairline px-3 py-2">
                        {!hasText ? (
                          <p className="text-meta text-fg-secondary">本段当前无内容</p>
                        ) : (
                          <div>
                            <div className="mb-1.5 flex items-center justify-end">
                              <SegmentCopyButton text={seg.text} label={segTitle} />
                            </div>
                            <pre className="max-h-56 overflow-y-auto font-mono text-code whitespace-pre-wrap break-words text-fg select-text">
                              {seg.text}
                            </pre>
                          </div>
                        )}
                      </div>
                    </Collapse>
                  </div>
                );
              })}
            </div>
          </section>

          <section aria-label="轮次运行时上下文预览" className="border-t border-hairline pt-3">
            <h3 className="text-meta font-medium text-fg-secondary">
              轮次运行时上下文预览
            </h3>
            <p className="mt-1 text-meta text-fg-secondary">
              不进入 System Prompt，仅在变化时随用户消息增量注入，不破坏前缀缓存。
            </p>
            <div className="mt-1.5 rounded-sm border border-hairline bg-surface-subtle">
              <button
                type="button"
                aria-expanded={turnContextExpanded}
                aria-controls={`${baseId}-turn-context`}
                onClick={() => setTurnContextExpanded((prev) => !prev)}
                className="flex w-full items-center justify-between gap-2 px-3 py-2 text-left text-ui transition-colors duration-140 ease-apple hover:bg-fill-hover focus-visible:ring-2 focus-visible:ring-accent focus-visible:outline-none"
              >
                <span className="flex min-w-0 items-center gap-1.5 font-medium text-fg">
                  <ChevronRight
                    size={14}
                    strokeWidth={1.6}
                    aria-hidden
                    className={cn(
                      "shrink-0 text-fg-secondary transition-transform duration-140 ease-apple",
                      turnContextExpanded && "rotate-90",
                    )}
                  />
                  <span>轮次运行时上下文</span>
                </span>
                <span className="shrink-0 text-meta text-fg-secondary">只读预览</span>
              </button>

              <Collapse open={turnContextExpanded} id={`${baseId}-turn-context`}>
                <div className="border-t border-hairline px-3 py-2">
                  {preview.turnContextPreview.trim() === "" ? (
                    <p className="text-meta text-fg-secondary">当前无轮次运行时上下文</p>
                  ) : (
                    <div>
                      <div className="mb-1.5 flex items-center justify-end">
                        <SegmentCopyButton
                          text={preview.turnContextPreview}
                          label="轮次运行时上下文"
                        />
                      </div>
                      <pre className="max-h-40 overflow-y-auto font-mono text-code whitespace-pre-wrap break-words text-fg select-text">
                        {preview.turnContextPreview}
                      </pre>
                    </div>
                  )}
                </div>
              </Collapse>
            </div>
          </section>

          {preview.diagnostics.length > 0 && (
            <section aria-label="提示词诊断" className="border-t border-hairline pt-3">
              <h3 className="text-meta font-medium text-fg-secondary">
                编译与发现诊断（{preview.diagnostics.length}）
              </h3>
              <ul className="mt-1.5 space-y-1.5">
                {preview.diagnostics.map((diag, idx) => (
                  <li
                    key={`${diag.code}:${diag.sourcePath ?? ""}:${idx}`}
                    title={diag.code}
                    className={cn(
                      "flex items-start gap-2 rounded-sm px-3 py-2 text-meta",
                      DIAGNOSTIC_CONTAINER_CLASS[diag.severity],
                    )}
                  >
                    <DiagnosticIcon severity={diag.severity} />
                    <div className="min-w-0 flex-1 space-y-0.5">
                      <p className="break-words">{diag.message}</p>
                      {diag.sourcePath && (
                        <p className="font-mono break-all opacity-90">{diag.sourcePath}</p>
                      )}
                      {diag.originalBytes !== undefined && diag.keptBytes !== undefined && (
                        <p className="tabular-nums opacity-90">
                          保留 {formatPromptBytes(diag.keptBytes)} / 原{" "}
                          {formatPromptBytes(diag.originalBytes)}
                        </p>
                      )}
                    </div>
                  </li>
                ))}
              </ul>
            </section>
          )}
        </div>
      ) : null}
    </Dialog>
  );
}
