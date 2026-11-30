// 与 src-tauri 的 `AppInfo`（serde camelCase）一一对应，契约由 src-tauri/tests/app_info.rs 锁住。
export interface AppInfo {
  coreName: string;
  coreVersion: string;
  shellVersion: string;
}
