// 行内控件宽度阶梯（docs/design/patterns.md 第 7 节“行内控件宽度”）：
// field 是设置行里文本输入、Select 与“输入框 + 按钮”组合的统一宽度；compact 只给短数字；
// fill 用于 FieldCluster 内部或块级/网格容器内填满父容器可用宽度（flex 容器内由 flex-1 分配剩余空间，
// 非 flex 块级/网格容器内由 w-full 生效，避免 <input> 回落默认 size=20 撑宽溢出）。
// 宽度只能经这里的档位取，TextField / Select 不收 className，避免各调用点手写 w-44 / w-56 导致同组控件参差。
export const CONTROL_WIDTH_CLASS = {
  field: "w-60 max-w-full",
  compact: "w-24",
  fill: "w-full min-w-0 flex-1",
} as const;

export type ControlWidth = keyof typeof CONTROL_WIDTH_CLASS;
