import { useId, type ReactNode } from "react";

// 设置页与插件声明式面板共用的分组行（docs/design/patterns.md 第 7 节）。
// 两个组件都不收 className：插件 Schema 只能传数据，不能注入样式，否则同一套设置会长出多种外观。

export interface SettingsGroupProps {
  title: string;
  children: ReactNode;
}

export function SettingsGroup({ title, children }: SettingsGroupProps) {
  const titleId = useId();
  return (
    <div role="group" aria-labelledby={titleId}>
      {/* 不用 h2/h3：分组可能嵌在不同层级的页面里，标题层级由外层决定，这里只提供可访问名称。 */}
      <div id={titleId} className="mb-2 px-1 text-ui font-medium text-fg-secondary">
        {title}
      </div>
      {/* divide-y 只在相邻行之间画线，首行上方与末行下方不会出现分隔线。 */}
      <div className="divide-y divide-hairline rounded-md bg-surface-subtle">{children}</div>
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
  // field：select、输入框等可被 label 关联的控件。action：按钮，自身文字就是名称，
  // 若用 label 关联，行标签会顶替“清除”成为名称，所以改为把行标签放进描述。
  kind?: "field" | "action";
  // 用渲染函数下发属性，而不是 cloneElement 偷偷改写子元素；两种 kind 都直接展开 ids。
  control: (ids: SettingsRowControlProps) => ReactNode;
}

export function SettingsRow({ label, description, kind = "field", control }: SettingsRowProps) {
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
      <div className="min-w-0 flex-1">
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
      <div className="shrink-0">{control(ids)}</div>
    </div>
  );
}
