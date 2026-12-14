import { useId, type ReactNode } from "react";

// 设置页与插件声明式面板共用的分组区块与分组行（docs/design/patterns.md 第 7 节）。
// 全部原语都不收 className：插件 Schema 只能传数据，各设置区块也共享同一标题行间距，避免自行漂移。

export interface SettingsSectionProps {
  title: string;
  // 标题旁的精简只读反馈状态（如同步进度或批量测试汇总）。
  status?: ReactNode;
  // 标题行右侧的动作插槽（实框/实心按钮须使用 size="md"，轻量 plain 文字钮可用 size="sm"）。
  action?: ReactNode;
  children: ReactNode;
}

export function SettingsSection({ title, status, action, children }: SettingsSectionProps) {
  const titleId = useId();
  const hasHeaderExtras = Boolean(status || action);

  return (
    <section aria-labelledby={titleId} data-settings-section>
      {hasHeaderExtras ? (
        <div
          data-settings-section-header
          className="mb-2 flex flex-wrap items-center justify-between gap-2 px-1"
        >
          <div className="flex min-w-0 items-center gap-2">
            <h2 id={titleId} className="text-meta font-medium text-fg-secondary">
              {title}
            </h2>
            {status}
          </div>
          {action && <div className="flex shrink-0 items-center gap-1.5">{action}</div>}
        </div>
      ) : (
        <h2
          id={titleId}
          data-settings-section-header
          className="mb-2 px-1 text-meta font-medium text-fg-secondary"
        >
          {title}
        </h2>
      )}
      {children}
    </section>
  );
}

export interface SettingsGroupProps {
  title: string;
  // 标题行右侧的轻量动作插槽（如“添加规则”“恢复默认”），避免把组级动作伪装成独立数据行。
  action?: ReactNode;
  children: ReactNode;
}

export function SettingsGroup({ title, action, children }: SettingsGroupProps) {
  const titleId = useId();
  return (
    <div role="group" aria-labelledby={titleId} data-settings-section>
      <div
        data-settings-section-header
        className="mb-2 flex items-center justify-between gap-2 px-1"
      >
        {/* 不用 h2/h3：分组可能嵌在不同层级的页面里，标题层级由外层决定，这里只提供可访问名称。 */}
        <div id={titleId} className="text-meta font-medium text-fg-secondary">
          {title}
        </div>
        {action && <div className="flex shrink-0 items-center gap-1.5">{action}</div>}
      </div>
      {/* divide-y 只在相邻行之间画线，首行上方与末行下方不会出现分隔线；抬升纯白/深卡片配合细腻轮廓确立层次。 */}
      <div className="divide-y divide-hairline rounded-md bg-surface-raised shadow-card">
        {children}
      </div>
    </div>
  );
}

export interface SettingsRowControlProps {
  id?: string;
  "aria-describedby"?: string;
}

export interface SettingsRowProps {
  label: string;
  description?: string;
  // 可选 16px 线性图标，居左与行标题垂直居中对齐。
  icon?: ReactNode;
  // field：select、输入框等可被 label 关联的控件。action：按钮，自身文字就是名称，
  // 若用 label 关联，行标签会顶替“清除”成为名称，所以改为把行标签放进描述。
  kind?: "field" | "action";
  // 用渲染函数下发属性，而不是 cloneElement 偷偷改写子元素；两种 kind 都直接展开 ids。
  control: (ids: SettingsRowControlProps) => ReactNode;
}

export function SettingsRow({
  label,
  description,
  icon,
  kind = "field",
  control,
}: SettingsRowProps) {
  const controlId = useId();
  const labelId = useId();
  const descriptionId = useId();
  const ids: SettingsRowControlProps =
    kind === "action"
      ? { "aria-describedby": description ? `${labelId} ${descriptionId}` : labelId }
      : { id: controlId, ...(description && { "aria-describedby": descriptionId }) };
  // break-words：插件 Schema 可能传入环境变量名、URL 这类无断点长串，不换行会盖住右侧控件。
  const labelClass = "block text-ui break-words text-fg";

  return (
    <div data-settings-row className="flex min-h-11 items-center justify-between gap-4 px-4 py-2.5">
      <div className={icon ? "flex min-w-0 flex-1 items-center gap-2.5" : "min-w-0 flex-1"}>
        {icon && <span className="flex shrink-0 items-center text-fg-secondary">{icon}</span>}
        <div className={icon ? "min-w-0 flex-1" : undefined}>
          {kind === "action" ? (
            <span id={labelId} className={labelClass}>
              {label}
            </span>
          ) : (
            <label htmlFor={controlId} className={labelClass}>
              {label}
            </label>
          )}
          {description && (
            <p id={descriptionId} className="mt-0.5 text-meta break-words text-fg-secondary">
              {description}
            </p>
          )}
        </div>
      </div>
      <div className="shrink-0">{control(ids)}</div>
    </div>
  );
}
