import type { ReactNode } from "react";

import { cn } from "@/lib/cn";

// 类名必须写成完整字面量，Tailwind 才能扫描到并生成 CSS；不能用 `bg-${token}` 拼接。
// 色卡全部走语义类，展示的是 Token 名而不是原始色值，不需要豁免注释。
const SWATCHES: { token: string; box: string; sample?: string }[] = [
  { token: "surface-canvas", box: "bg-surface-canvas" },
  { token: "surface-sidebar", box: "bg-surface-sidebar" },
  { token: "surface-subtle", box: "bg-surface-subtle" },
  { token: "surface-raised", box: "bg-surface-raised" },
  { token: "surface-glass", box: "bg-surface-glass" },
  { token: "fill-hover", box: "bg-fill-hover" },
  { token: "fill-active", box: "bg-fill-active" },
  { token: "fill-selected", box: "bg-fill-selected" },
  { token: "control-track", box: "bg-control-track" },
  { token: "control-active", box: "bg-control-active" },
  { token: "control-knob", box: "bg-control-knob" },
  { token: "fg", box: "text-fg", sample: "Aa 文字" },
  { token: "fg-secondary", box: "text-fg-secondary", sample: "Aa 文字" },
  { token: "fg-tertiary", box: "text-fg-tertiary", sample: "Aa 文字" },
  { token: "ink", box: "bg-ink" },
  { token: "ink-hover", box: "bg-ink-hover" },
  { token: "on-ink", box: "bg-ink text-on-ink", sample: "Aa 文字" },
  { token: "hairline", box: "border-2 border-hairline" },
  { token: "border-strong", box: "border-2 border-border-strong" },
  { token: "accent", box: "text-accent", sample: "Aa 强调" },
  { token: "accent-soft", box: "bg-accent-soft" },
  { token: "accent-tint", box: "border border-accent-border bg-accent-tint" },
  { token: "on-accent", box: "bg-accent text-on-accent", sample: "Aa 文字" },
  { token: "success", box: "text-success", sample: "Aa 连通" },
  { token: "success-soft", box: "bg-success-soft" },
  { token: "warning", box: "text-warning", sample: "Aa 高风险" },
  { token: "warning-soft", box: "bg-warning-soft" },
  { token: "danger", box: "text-danger", sample: "Aa 报错" },
  { token: "danger-soft", box: "bg-danger-soft" },
  { token: "on-danger", box: "bg-danger text-on-danger", sample: "Aa 文字" },
];

const TYPE_SCALE = [
  { name: "text-title", spec: "20 / 1.3 / 600", className: "text-title" },
  { name: "text-heading", spec: "15 / 1.4 / 600", className: "text-heading" },
  { name: "text-body", spec: "14 / 1.65 / 400", className: "text-body" },
  { name: "text-ui", spec: "13 / 1.4 / 400", className: "text-ui" },
  { name: "text-code", spec: "13 / 1.55 / 400", className: "text-code font-mono" },
  { name: "text-meta", spec: "12 / 1.4 / 400", className: "text-meta tabular-nums" },
];

const RADII = [
  { name: "rounded-xs · 6px", className: "rounded-xs" },
  { name: "rounded-sm · 8px", className: "rounded-sm" },
  { name: "rounded-md · 12px", className: "rounded-md" },
  { name: "rounded-lg · 16px", className: "rounded-lg" },
];

const SHADOWS = [
  { name: "shadow-sheet", className: "shadow-sheet" },
  { name: "shadow-card", className: "shadow-card" },
  { name: "shadow-composer", className: "shadow-composer" },
  { name: "shadow-popover", className: "shadow-popover" },
];

function Section({ title, children }: { title: string; children: ReactNode }) {
  return (
    <section className="mt-10">
      <h2 className="mb-3 text-heading text-fg">{title}</h2>
      {children}
    </section>
  );
}

// 底部标尺分区：全部语义色、六档字号、4 档圆角与 2 档阴影，亮/暗切换时逐项对照。
export function Scales() {
  return (
    <div className="mx-auto max-w-[960px] px-6 pb-16">
      <Section title="语义色">
        <ul className="grid grid-cols-4 gap-3">
          {SWATCHES.map((s) => (
            <li key={s.token}>
              <div className={cn("flex h-12 items-center justify-center rounded-sm border border-hairline text-ui", s.box)}>
                {s.sample}
              </div>
              <p className="mt-1 font-mono text-meta text-fg-secondary">{s.token}</p>
            </li>
          ))}
        </ul>
      </Section>
      <Section title="字号阶梯">
        <ul className="space-y-2">
          {TYPE_SCALE.map((t) => (
            <li key={t.name} className="grid grid-cols-[220px_1fr] items-baseline gap-4">
              <span className="font-mono text-meta text-fg-secondary tabular-nums">{`${t.name} · ${t.spec}`}</span>
              <span className={cn("text-fg", t.className)}>静谧精密的桌面工作台 Quiet precision 0123456789</span>
            </li>
          ))}
        </ul>
      </Section>
      <Section title="圆角与阴影">
        <div className="flex flex-wrap items-end gap-6">
          {RADII.map((r) => (
            <figure key={r.name}>
              <div className={cn("size-16 bg-surface-subtle", r.className)} />
              <figcaption className="mt-1 font-mono text-meta text-fg-secondary">{r.name}</figcaption>
            </figure>
          ))}
          {SHADOWS.map((s) => (
            <figure key={s.name}>
              <div className={cn("h-16 w-40 rounded-md bg-surface-raised", s.className)} />
              <figcaption className="mt-1 font-mono text-meta text-fg-secondary">{s.name}</figcaption>
            </figure>
          ))}
        </div>
      </Section>
    </div>
  );
}
