// 工作台与设置页导航视图枚举（纯前端导航态，严禁被 services 或 ipc-* 引用）。

export type WorkbenchView = "chat" | "settings";

export type SettingsTabId = "general" | "providers" | "security" | "about";
