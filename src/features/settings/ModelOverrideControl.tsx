import { SlidersHorizontal } from "lucide-react";
import { useEffect, useId, useRef, type KeyboardEvent as ReactKeyboardEvent, type Ref } from "react";

import { Button } from "@/lib/ui/button";
import { TextField } from "@/lib/ui/text-field";
import {
  formatContextWindowCompact,
  formatMetadataSourceLabel,
  formatModelMetaTooltip,
  formatModelPricingCompact,
} from "@/shared/model-metadata";
import type { ResolvedModelMetaDto } from "@/types/ipc-provider";

import {
  EMPTY_MODEL_OVERRIDE_INPUT,
  isModelOverrideDraftEmpty,
  type EffectiveModelMetaPreview,
  type ModelOverrideDraftInput,
} from "./model-overrides-draft";

export interface ModelOverrideButtonProps {
  buttonRef?: Ref<HTMLButtonElement>;
  modelId: string;
  preview: EffectiveModelMetaPreview;
  expanded: boolean;
  disabled: boolean;
  onToggle: () => void;
}

export function ModelOverrideButton({
  buttonRef,
  modelId,
  preview,
  expanded,
  disabled,
  onToggle,
}: ModelOverrideButtonProps) {
  if (preview.errorMessage !== null) {
    return (
      <Button
        ref={buttonRef}
        variant="plain"
        aria-label={`设置模型 ${modelId} 覆写（输入无效）`}
        aria-expanded={expanded}
        title={preview.errorMessage}
        className="h-7 shrink-0 gap-1 px-2 text-meta text-danger hover:text-danger"
        disabled={disabled}
        onClick={onToggle}
      >
        <SlidersHorizontal size={12} strokeWidth={1.6} aria-hidden />
        <span>覆写无效</span>
      </Button>
    );
  }

  const compactWindow =
    preview.contextWindow !== undefined ? formatContextWindowCompact(preview.contextWindow) : null;
  const sourceLabel = preview.contextWindowSource
    ? formatMetadataSourceLabel(preview.contextWindowSource)
    : null;
  const compactPricing = formatModelPricingCompact(preview.pricing);
  const hasAnyDisplay = compactWindow !== null || compactPricing !== null || preview.hasOverride;

  const ariaParts = [
    compactWindow && sourceLabel ? `${compactWindow} ${sourceLabel}` : compactWindow,
    compactPricing,
  ].filter((part): part is string => Boolean(part));

  const ariaLabel = hasAnyDisplay
    ? `设置模型 ${modelId} 覆写（${ariaParts.length > 0 ? ariaParts.join(" · ") : "已覆写"}）`
    : `设置模型 ${modelId} 覆写`;
  const tooltip = hasAnyDisplay
    ? formatModelMetaTooltip(modelId, preview) || "已配置单模型覆写"
    : "配置展示名、上下文窗口与单价覆写";

  const isWindowOverride = preview.contextWindowSource === "override";
  const isPricingOverride = preview.pricingSource === "override";

  return (
    <Button
      ref={buttonRef}
      variant="plain"
      aria-label={ariaLabel}
      aria-expanded={expanded}
      title={tooltip}
      className="h-7 shrink-0 gap-1 px-2 text-meta text-fg-secondary tabular-nums hover:text-fg"
      disabled={disabled}
      onClick={onToggle}
    >
      <SlidersHorizontal size={12} strokeWidth={1.6} aria-hidden className="shrink-0" />
      {!hasAnyDisplay ? (
        <span>覆写</span>
      ) : (
        <span className="inline-flex items-center gap-1">
          {compactWindow !== null && (
            <span className={isWindowOverride ? "font-medium text-fg" : undefined}>
              {compactWindow}
              {sourceLabel ? ` ${sourceLabel}` : ""}
            </span>
          )}
          {compactWindow !== null && compactPricing !== null && (
            <span aria-hidden className="text-fg-tertiary">
              ·
            </span>
          )}
          {compactPricing !== null && (
            <span className={isPricingOverride ? "font-medium text-fg" : undefined}>
              {compactPricing}
            </span>
          )}
          {compactWindow === null && compactPricing === null && (
            <span className="font-medium text-fg">已覆写</span>
          )}
        </span>
      )}
    </Button>
  );
}

export interface ModelOverrideSubRowProps {
  modelId: string;
  overrideInput: ModelOverrideDraftInput;
  resolvedMeta?: ResolvedModelMetaDto;
  errorMessage: string | null;
  revealNonce: number;
  disabled: boolean;
  onChange: (next: ModelOverrideDraftInput) => void;
  onClose: () => void;
}

export function ModelOverrideSubRow({
  modelId,
  overrideInput,
  resolvedMeta,
  errorMessage,
  revealNonce,
  disabled,
  onChange,
  onClose,
}: ModelOverrideSubRowProps) {
  const baseId = useId();
  const rowRef = useRef<HTMLDivElement | null>(null);
  const firstInputRef = useRef<HTMLInputElement | null>(null);
  const onCloseRef = useRef(onClose);

  useEffect(() => {
    onCloseRef.current = onClose;
  });

  useEffect(() => {
    rowRef.current?.scrollIntoView?.({ block: "nearest" });
    firstInputRef.current?.focus();
  }, [modelId, revealNonce]);

  useEffect(() => {
    if (disabled) return;
    const handleKeyDown = (event: KeyboardEvent) => {
      if (event.key !== "Escape" || event.defaultPrevented || event.isComposing) return;
      if (!(event.target instanceof Node) || !rowRef.current?.contains(event.target)) return;
      event.preventDefault();
      event.stopPropagation();
      onCloseRef.current();
    };
    window.addEventListener("keydown", handleKeyDown, true);
    return () => window.removeEventListener("keydown", handleKeyDown, true);
  }, [disabled]);

  function updateField(field: keyof ModelOverrideDraftInput, value: string) {
    onChange({ ...overrideInput, [field]: value });
  }

  function handleInputKeyDown(event: ReactKeyboardEvent<HTMLInputElement>) {
    if (event.key === "Enter" && !event.nativeEvent.isComposing) {
      event.preventDefault();
      onClose();
    }
  }

  const displayNameId = `${baseId}-display-name`;
  const contextWindowId = `${baseId}-context-window`;
  const maxOutputId = `${baseId}-max-output`;
  const inputPriceId = `${baseId}-price-input`;
  const outputPriceId = `${baseId}-price-output`;
  const cacheReadPriceId = `${baseId}-price-cache-read`;
  const cacheWritePriceId = `${baseId}-price-cache-write`;

  const hasAnyInput = !isModelOverrideDraftEmpty(overrideInput);

  return (
    <div
      ref={rowRef}
      className="space-y-2.5 border-t border-hairline bg-surface-subtle px-3 py-2.5 pl-8"
    >
      <div className="grid grid-cols-1 gap-2 sm:grid-cols-3">
        <div className="min-w-0 space-y-1">
          <label htmlFor={displayNameId} className="block text-meta text-fg-secondary">
            展示名称
          </label>
          <div className="flex">
            <TextField
              ref={firstInputRef}
              id={displayNameId}
              width="fill"
              value={overrideInput.displayName}
              disabled={disabled}
              onChange={(event) => updateField("displayName", event.target.value)}
              onKeyDown={handleInputKeyDown}
              placeholder={resolvedMeta?.displayName ?? "留空沿用默认"}
            />
          </div>
        </div>
        <div className="min-w-0 space-y-1">
          <label htmlFor={contextWindowId} className="block text-meta text-fg-secondary">
            上下文窗口
          </label>
          <div className="flex">
            <TextField
              id={contextWindowId}
              width="fill"
              inputMode="numeric"
              value={overrideInput.contextWindow}
              disabled={disabled}
              onChange={(event) => updateField("contextWindow", event.target.value)}
              onKeyDown={handleInputKeyDown}
              placeholder={
                resolvedMeta ? `${resolvedMeta.contextWindow}（当前）` : "1024–10000000"
              }
            />
          </div>
        </div>
        <div className="min-w-0 space-y-1">
          <label htmlFor={maxOutputId} className="block text-meta text-fg-secondary">
            输出 Token 上限
          </label>
          <div className="flex">
            <TextField
              id={maxOutputId}
              width="fill"
              inputMode="numeric"
              value={overrideInput.maxOutputTokens}
              disabled={disabled}
              onChange={(event) => updateField("maxOutputTokens", event.target.value)}
              onKeyDown={handleInputKeyDown}
              placeholder={
                resolvedMeta?.maxOutputTokens !== undefined
                  ? `${resolvedMeta.maxOutputTokens}（当前）`
                  : "1–2000000"
              }
            />
          </div>
        </div>
      </div>

      <div className="space-y-1.5">
        <div className="text-meta text-fg-secondary">百万 Token 单价（USD，留空沿用默认）</div>
        <div className="grid grid-cols-2 gap-2 sm:grid-cols-4">
          <div className="min-w-0 space-y-1">
            <label htmlFor={inputPriceId} className="block text-meta text-fg-secondary">
              输入单价 ($/1M)
            </label>
            <div className="flex">
              <TextField
                id={inputPriceId}
                width="fill"
                inputMode="decimal"
                value={overrideInput.inputPerMillion}
                disabled={disabled}
                onChange={(event) => updateField("inputPerMillion", event.target.value)}
                onKeyDown={handleInputKeyDown}
                placeholder={
                  resolvedMeta?.pricing ? String(resolvedMeta.pricing.inputPerMillion) : "必填"
                }
              />
            </div>
          </div>
          <div className="min-w-0 space-y-1">
            <label htmlFor={outputPriceId} className="block text-meta text-fg-secondary">
              输出单价 ($/1M)
            </label>
            <div className="flex">
              <TextField
                id={outputPriceId}
                width="fill"
                inputMode="decimal"
                value={overrideInput.outputPerMillion}
                disabled={disabled}
                onChange={(event) => updateField("outputPerMillion", event.target.value)}
                onKeyDown={handleInputKeyDown}
                placeholder={
                  resolvedMeta?.pricing ? String(resolvedMeta.pricing.outputPerMillion) : "必填"
                }
              />
            </div>
          </div>
          <div className="min-w-0 space-y-1">
            <label htmlFor={cacheReadPriceId} className="block text-meta text-fg-secondary">
              缓存读 ($/1M)
            </label>
            <div className="flex">
              <TextField
                id={cacheReadPriceId}
                width="fill"
                inputMode="decimal"
                value={overrideInput.cacheReadPerMillion}
                disabled={disabled}
                onChange={(event) => updateField("cacheReadPerMillion", event.target.value)}
                onKeyDown={handleInputKeyDown}
                placeholder={
                  resolvedMeta?.pricing?.cacheReadPerMillion !== undefined
                    ? String(resolvedMeta.pricing.cacheReadPerMillion)
                    : "可选"
                }
              />
            </div>
          </div>
          <div className="min-w-0 space-y-1">
            <label htmlFor={cacheWritePriceId} className="block text-meta text-fg-secondary">
              缓存写 ($/1M)
            </label>
            <div className="flex">
              <TextField
                id={cacheWritePriceId}
                width="fill"
                inputMode="decimal"
                value={overrideInput.cacheWritePerMillion}
                disabled={disabled}
                onChange={(event) => updateField("cacheWritePerMillion", event.target.value)}
                onKeyDown={handleInputKeyDown}
                placeholder={
                  resolvedMeta?.pricing?.cacheWritePerMillion !== undefined
                    ? String(resolvedMeta.pricing.cacheWritePerMillion)
                    : "可选"
                }
              />
            </div>
          </div>
        </div>
      </div>

      <div className="flex flex-wrap items-center justify-between gap-2">
        <div className="min-w-0 flex-1">
          {errorMessage && <p className="text-meta text-danger">{errorMessage}</p>}
        </div>
        <div className="flex shrink-0 items-center gap-1">
          {hasAnyInput && (
            <Button
              variant="plain"
              size="sm"
              disabled={disabled}
              onClick={() => {
                onChange(EMPTY_MODEL_OVERRIDE_INPUT);
                firstInputRef.current?.focus();
              }}
            >
              恢复默认
            </Button>
          )}
          <Button variant="outline" size="sm" disabled={disabled} onClick={onClose}>
            完成
          </Button>
        </div>
      </div>
    </div>
  );
}
