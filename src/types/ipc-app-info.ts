// 与 crates/agent-runtime/src/dto/common.rs 的 `AppInfo`（serde camelCase）一一对应，
// 契约由 src-tauri/tests/app_info.rs 与 src/test/ipc-golden-contract.test.ts 双向锁住。
export interface AppInfo {
  coreName: string;
  coreVersion: string;
  shellVersion: string;
}
