// E2E（Chromium）与 Vitest（jsdom）共享的 Tauri 2 IPC 模拟内核统一入口（薄命令 stub）。
// 约束：零运行时外部依赖、零 Node API，内部实现拆分为 `./tauri-mock/*` 领域子模块；
// e2e/tauri-mock.ts 递归转译本地 `./tauri-mock/*` 模块图注入浏览器，desktop-harness 直接 ESM 导入。

export type {
  ChannelPacket,
  CommandOutcome,
  MockRefreshModelsOutcome,
  MockResolveApprovalOutcome,
  MockSendPlan,
  MockTestModelOutcome,
  RecordedInvokeCall,
  TauriEventPluginInternals,
  TauriInternalsBridge,
  TauriMockCore,
  TauriMockCoreConfig,
  TauriMockHooks,
} from "./tauri-mock/types";

export {
  DEFAULT_DENIED_PATTERNS,
  makeDefaultSecurityPolicy,
  makeDefaultStatus,
  makeDefaultTerminalShells,
  UNIVERSAL_EFFORTS,
} from "./tauri-mock/defaults";

export { createTauriMockCore } from "./tauri-mock/router";
