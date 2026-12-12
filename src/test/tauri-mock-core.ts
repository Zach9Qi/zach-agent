// E2E（Chromium）与 Vitest（jsdom）共享的 Tauri 2 IPC 模拟内核对外统一入口。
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
  TauriInternalsBridge,
  TauriMockCore,
  TauriMockCoreConfig,
  TauriMockHooks,
} from "./tauri-mock/types";

export {
  clonePolicy,
  cloneStatus,
  cloneTerminalShells,
  convergeModelRefs,
  DEFAULT_DENIED_PATTERNS,
  hasControlChar,
  makeDefaultSecurityPolicy,
  makeDefaultStatus,
  makeDefaultTerminalShells,
  parseChannelToken,
  recordRecentModel,
  resolveAutoShellOption,
  UNIVERSAL_EFFORTS,
  validateBaseUrl,
  validateWorkspacePath,
} from "./tauri-mock/defaults";

export { createTauriMockCore } from "./tauri-mock/router";
