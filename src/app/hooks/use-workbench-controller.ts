import { useCallback, useEffect, useLayoutEffect, useRef, useState } from "react";

import { useChatDomain } from "@/features/chat/state/use-chat-domain";
import { useRightPane } from "@/features/right-pane/state/use-right-pane";
import { usePromptAssets } from "@/features/settings/prompts/use-prompt-assets";
import { useRuntimeSettings } from "@/features/settings/state/use-runtime-settings";
import { useTerminalSessions } from "@/features/terminal/state/use-terminal-sessions";
import { useWindowBackground } from "@/features/window-chrome/use-window-background";
import { useWindowMaximized } from "@/features/window-chrome/use-window-maximized";
import {
  applyThemePreference,
  readThemePreference,
  saveThemePreference,
  type ThemePreference,
} from "@/lib/theme";
import { isTauriDesktop } from "@/services/window";
import { resolveWorkspaceContentTrust } from "@/shared/workspace-trust";
import type {
  ReasoningEffort,
  RuntimeStatusDto,
  SetDefaultModelPolicyInput,
} from "@/types/ipc-provider";
import type { RightPaneModuleId, SettingsTabId, WorkbenchView } from "@/types/ui-navigation";

/**
 * 顶层工作台薄组合控制器（ADR-0029 第 2 节）：
 * 仅串联 chat / settings / right-pane / terminal 四个领域状态入口及少量跨面板联动与窗口壳层状态，
 * 不直接持有业务状态机或调用业务 services。
 */
export function useWorkbenchController(
  rightPaneModuleIds: readonly RightPaneModuleId[] = [],
  devRightPanePreview = false,
) {
  const [isDesktop] = useState<boolean>(() => isTauriDesktop());
  const [theme, setTheme] = useState<ThemePreference>(() => readThemePreference());
  const [view, setView] = useState<WorkbenchView>("chat");
  const [settingsTab, setSettingsTab] = useState<SettingsTabId>("general");
  const [sidebarCollapsed, setSidebarCollapsed] = useState(false);

  const clearMissingApiKeyErrorsRef = useRef<() => void>(() => {});
  const handleApiKeyReady = useCallback(() => {
    clearMissingApiKeyErrorsRef.current();
  }, []);

  const runtime = useRuntimeSettings({
    isDesktop,
    onApiKeyReady: handleApiKeyReady,
  });

  const chat = useChatDomain({
    isDesktop,
    view,
    activeModel: runtime.activeModel,
    defaultApprovalMode: runtime.defaultApprovalMode,
    runtimeStatus: runtime.chatRuntime.status,
    securityPolicy: runtime.securityPolicy,
    onRunStarted: runtime.refreshRuntimeStatus,
    onWorkspaceTrustGranted: runtime.refreshSecurityPolicy,
    onSetWorkspaceContentTrust: runtime.handleSetWorkspaceContentTrust,
    onApplyPresetModel: runtime.handleSelectActiveModel,
    onApplyPresetReasoningEffort: runtime.chatRuntime.onSetReasoningEffort,
    onRestoreChatDefaults: runtime.applyChatDefaults,
  });

  const workspaceRoot = chat.viewModel.workspace.root;
  const workspaceContentTrust = resolveWorkspaceContentTrust(runtime.securityPolicy, workspaceRoot);
  const workspaceTrustKey =
    workspaceContentTrust.status === "trusted" || workspaceContentTrust.status === "untrusted"
      ? `${workspaceContentTrust.status}:${workspaceContentTrust.workspaceKey}`
      : workspaceContentTrust.status;

  const prompts = usePromptAssets({
    enabled: isDesktop && view === "settings",
    workspaceRoot,
    workspaceTrustKey,
    onPresetsMutated: chat.refreshPresets,
  });

  useEffect(() => {
    clearMissingApiKeyErrorsRef.current = chat.clearMissingApiKeyErrors;
  }, [chat.clearMissingApiKeyErrors]);

  const isEmptyNewSessionIdle =
    chat.viewModel.conversation.sessionId === null && !chat.viewModel.conversation.isStreaming;
  const isEmptyNewSessionIdleRef = useRef(isEmptyNewSessionIdle);

  useEffect(() => {
    isEmptyNewSessionIdleRef.current = isEmptyNewSessionIdle;
  }, [isEmptyNewSessionIdle]);

  const windowMaximized = useWindowMaximized(
    isDesktop && (runtime.effectivePlatform === "windows" || runtime.effectivePlatform === "linux"),
  );

  const rightPane = useRightPane({
    view,
    platform: runtime.effectivePlatform,
    moduleIds: rightPaneModuleIds,
    sidebarCollapsed,
    setSidebarCollapsed,
    shortcutDisabled:
      chat.viewModel.rewindDialog !== null ||
      chat.viewModel.workspace.pendingTrustPromptRoot !== null,
  });

  const terminals = useTerminalSessions({
    isDesktop,
    currentWorkspaceRoot: chat.viewModel.workspace.root,
    terminalPaneForeground:
      !devRightPanePreview && rightPane.open && rightPane.activeModuleId === "terminal",
    getViewportRect: rightPane.getViewportRect,
  });

  // 先于首次绘制与 useWindowBackground 的 CSS 变量读取写入 data-theme，避免亮暗切换首帧错拍。
  useLayoutEffect(() => {
    applyThemePreference(theme);
  }, [theme]);

  useWindowBackground(isDesktop, theme);

  function handleThemeChange(next: ThemePreference) {
    saveThemePreference(next);
    setTheme(next);
  }

  function openSettings(tab: SettingsTabId = "general") {
    chat.resetRewindForViewChange();
    chat.dismissContentTrustPrompt();
    setSettingsTab(tab);
    setView("settings");
    runtime.refreshTerminalShells();
    runtime.refreshSecurityPolicy();
  }

  function handleBackToChat() {
    setView("chat");
    chat.refreshActiveSessionContextStatus();
    chat.refreshPresets();
  }

  function handleNewSession() {
    const targetViewId = chat.startNewSession();
    setView("chat");
    void runtime
      .applyChatDefaults()
      .then((restoredStatus) =>
        chat.reapplyDefaultPresetRuntimeDefaults(targetViewId, restoredStatus),
      )
      .catch(() => undefined);
  }

  async function syncDraftDefaultsAfterSave(
    updated: RuntimeStatusDto | undefined,
  ): Promise<RuntimeStatusDto | undefined> {
    if (!updated) return undefined;
    if (!isEmptyNewSessionIdleRef.current) return updated;
    try {
      return await runtime.applyChatDefaults();
    } catch {
      return updated;
    }
  }

  async function handleSetDefaultModelPolicyWithSync(
    input: SetDefaultModelPolicyInput,
  ): Promise<RuntimeStatusDto | undefined> {
    return syncDraftDefaultsAfterSave(await runtime.setDefaultModelPolicy(input));
  }

  async function handleSetDefaultReasoningEffortWithSync(
    effort: ReasoningEffort | null,
  ): Promise<RuntimeStatusDto | undefined> {
    return syncDraftDefaultsAfterSave(await runtime.setDefaultReasoningEffort(effort));
  }

  function handleSelectSession(sessionId: string) {
    setView("chat");
    chat.selectSession(sessionId);
  }

  async function handleSelectModelWithContextRefresh(
    profileId: string,
    model: string,
  ): Promise<void> {
    chat.markManualModelOverride();
    await runtime.handleSelectActiveModel(profileId, model);
    chat.refreshActiveSessionContextStatus();
  }

  async function handleSetReasoningEffortWithOverride(
    effort: ReasoningEffort | null,
  ): Promise<void> {
    chat.markManualEffortOverride();
    await runtime.chatRuntime.onSetReasoningEffort(effort);
  }

  return {
    isDesktop,
    theme,
    view,
    settingsTab,
    sidebarCollapsed,
    chatScrollRef: chat.chatScrollRef,
    chatContentRef: chat.chatContentRef,
    windowMaximized,
    rightPane,
    terminals,
    prompts,
    runtime: {
      ...runtime,
      chatRuntime: {
        ...runtime.chatRuntime,
        onSetReasoningEffort: handleSetReasoningEffortWithOverride,
      },
      settingsRuntime: {
        ...runtime.settingsRuntime,
        onSetDefaultModelPolicy: handleSetDefaultModelPolicyWithSync,
        onSetDefaultReasoningEffort: handleSetDefaultReasoningEffortWithSync,
      },
    },
    chat: chat.viewModel,
    setSettingsTab,
    handleThemeChange,
    openSettings,
    handleBackToChat,
    handleNewSession,
    handleSelectSession,
    handleSelectModelWithContextRefresh,
  };
}
