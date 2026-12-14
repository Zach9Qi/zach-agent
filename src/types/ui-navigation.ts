// 工作台与设置页导航视图枚举（纯前端导航态，严禁被 services 或 ipc-* 引用）。

export type WorkbenchView = "chat" | "settings";

export type SettingsTabId = "general" | "providers" | "prompts" | "security" | "about";

/** 可扩展工作区面板模块标识：首期由 T-090 接入 terminal，预留 browser / preview 扩展位（ADR-0026）。 */
export type RightPaneModuleId = "terminal" | "browser" | "preview";

/** 工作区面板停靠方位：宽屏右侧并排或中/窄屏底部宽幅展开。 */
export type WorkbenchPaneDock = "right" | "bottom";
