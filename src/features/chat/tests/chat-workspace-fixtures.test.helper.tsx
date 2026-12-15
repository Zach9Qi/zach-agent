import { render } from "@testing-library/react";
import { vi } from "vitest";

import type { ApprovalDecision, IpcError } from "@/types/ipc-common";
import type { ReasoningEffort, RuntimeStatusDto } from "@/types/ipc-provider";
import type { ApprovalCardItem, ChatMessage } from "@/types/ui-chat";
import type { SettingsTabId } from "@/types/ui-navigation";

import { ChatWorkspace } from "../ChatWorkspace";
import { plainDraft, type ComposerDraft } from "../composer/slash-commands";

export const UNIVERSAL_EFFORTS: ReasoningEffort[] = ["low", "medium", "high", "xhigh", "max"];

export const readyStatus: RuntimeStatusDto = {
  platform: "windows",
  activeProfileId: "ant-main",
  activeModel: "claude-sonnet-4-5",
  defaultModelMode: "recent",
  defaultModel: null,
  reasoningEffort: null,
  defaultReasoningEffort: "high",
  supportedReasoningEfforts: UNIVERSAL_EFFORTS,
  maxSteps: null,
  autoCompactEnabled: true,
  autoCompactThresholdPercent: 85,
  providerPresets: [],
  favoriteModels: [],
  recentModels: [],
  profiles: [
    {
      id: "ant-main",
      name: "Anthropic 官方",
      preset: "anthropic",
      protocol: "anthropic_messages",
      baseUrl: "https://api.anthropic.com",
      maxOutputTokens: null,
      syncedModels: ["claude-sonnet-4-5"],
      customModels: ["claude-opus-4-1"],
      supportsModelListing: true,
      apiKeyConfigured: true,
      modelOverrides: {},
      resolvedModels: {},
    },
    {
      id: "chat-relay",
      name: "OpenAI Chat 网关",
      preset: "custom",
      protocol: "openai_chat_completions",
      baseUrl: "https://relay.example.com",
      custom: {
        protocol: "openai_chat_completions",
        baseUrl: "https://relay.example.com",
        includeUsage: true,
      },
      maxOutputTokens: null,
      syncedModels: ["deepseek-chat"],
      customModels: [],
      supportsModelListing: true,
      apiKeyConfigured: false,
      modelOverrides: {},
      resolvedModels: {},
    },
  ],
};

export function renderWorkspace(overrides?: {
  sessionId?: string | null;
  isDesktop?: boolean;
  runtimeStatus?: RuntimeStatusDto | null;
  messages?: ChatMessage[];
  draft?: string | ComposerDraft;
  isStreaming?: boolean;
  resumable?: boolean;
  chatError?: IpcError | null;
  workspaceRoot?: string | null;
  recentWorkspaces?: readonly string[];
  workspaceError?: IpcError | null;
  approvals?: readonly ApprovalCardItem[];
  onDraftChange?: (value: ComposerDraft) => void;
  onSend?: () => void;
  onStop?: () => void;
  onResumeSession?: () => void;
  onSkipRetryWait?: () => void;
  onOpenSettings?: (tab?: SettingsTabId) => void;
  onSelectActiveModel?: (profileId: string, model: string) => Promise<void>;
  onSetReasoningEffort?: (effort: ReasoningEffort | null) => Promise<void>;
  onSetModelFavorite?: (profileId: string, model: string, favorite: boolean) => Promise<void>;
  onPickWorkspace?: () => Promise<boolean>;
  onSelectWorkspace?: (path: string) => Promise<boolean>;
  onClearWorkspace?: () => Promise<boolean>;
  onResolveApproval?: (item: ApprovalCardItem, decision: ApprovalDecision) => void;
  rewindBusy?: boolean;
  onRequestRewind?: (message: ChatMessage) => void;
  focusComposerSignal?: number;
  showScrollToBottom?: boolean;
  onScrollToBottom?: () => void;
}) {
  return render(
    <ChatWorkspace
      isDesktop={overrides?.isDesktop ?? true}
      onOpenSettings={overrides?.onOpenSettings ?? vi.fn()}
      runtime={{
        status:
          overrides && "runtimeStatus" in overrides ? (overrides.runtimeStatus ?? null) : readyStatus,
        loading: false,
        error: null,
        ...(overrides?.onSelectActiveModel ? { onSelectModel: overrides.onSelectActiveModel } : {}),
        ...(overrides?.onSetReasoningEffort
          ? { onSetReasoningEffort: overrides.onSetReasoningEffort }
          : {}),
        ...(overrides?.onSetModelFavorite
          ? { onSetModelFavorite: overrides.onSetModelFavorite }
          : {}),
      }}
      conversation={{
        ...(overrides?.sessionId !== undefined ? { sessionId: overrides.sessionId } : {}),
        messages: overrides?.messages ?? [],
        draft:
          overrides?.draft === undefined
            ? plainDraft("测试输入")
            : typeof overrides.draft === "string"
              ? plainDraft(overrides.draft)
              : overrides.draft,
        isStreaming: overrides?.isStreaming ?? false,
        ...(overrides?.resumable !== undefined ? { resumable: overrides.resumable } : {}),
        error: overrides?.chatError ?? null,
        onDraftChange: overrides?.onDraftChange ?? vi.fn(),
        onSend: overrides?.onSend ?? vi.fn(),
        onStop: overrides?.onStop ?? vi.fn(),
        ...(overrides?.onResumeSession ? { onResumeSession: overrides.onResumeSession } : {}),
        ...(overrides?.onSkipRetryWait ? { onSkipRetryWait: overrides.onSkipRetryWait } : {}),
        ...(overrides?.focusComposerSignal !== undefined
          ? { focusComposerSignal: overrides.focusComposerSignal }
          : {}),
      }}
      workspace={{
        root: overrides?.workspaceRoot ?? null,
        ...(overrides?.recentWorkspaces ? { recent: overrides.recentWorkspaces } : {}),
        error: overrides?.workspaceError ?? null,
        ...(overrides?.onPickWorkspace ? { onPick: overrides.onPickWorkspace } : {}),
        ...(overrides?.onSelectWorkspace ? { onSelect: overrides.onSelectWorkspace } : {}),
        ...(overrides?.onClearWorkspace ? { onClear: overrides.onClearWorkspace } : {}),
      }}
      approvals={{
        items: overrides?.approvals ?? [],
        ...(overrides?.onResolveApproval ? { onResolve: overrides.onResolveApproval } : {}),
      }}
      rewind={{
        ...(overrides?.rewindBusy !== undefined ? { busy: overrides.rewindBusy } : {}),
        ...(overrides?.onRequestRewind ? { onRequest: overrides.onRequestRewind } : {}),
      }}
      scroll={{
        ...(overrides?.showScrollToBottom !== undefined
          ? { showToBottom: overrides.showScrollToBottom }
          : {}),
        ...(overrides?.onScrollToBottom ? { onScrollToBottom: overrides.onScrollToBottom } : {}),
      }}
    />,
  );
}
