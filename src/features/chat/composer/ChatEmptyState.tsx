import KeyRound from "~icons/lucide/key-round";
import MessageSquare from "~icons/lucide/message-square";
import Monitor from "~icons/lucide/monitor";
import SlidersHorizontal from "~icons/lucide/sliders-horizontal";
import Terminal from "~icons/lucide/terminal";

import { Button } from "@/lib/ui/button";
import type { IpcError } from "@/types/ipc-common";
import type { RuntimeStatusDto } from "@/types/ipc-provider";
import type { SettingsTabId } from "@/types/ui-navigation";

export interface ChatEmptyStateProps {
  isDesktop: boolean;
  runtimeStatus: RuntimeStatusDto | null;
  runtimeLoading: boolean;
  runtimeError: IpcError | null;
  sessionLoading: boolean;
  onOpenSettings: (tab?: SettingsTabId) => void;
}

/** 空白会话居中视图：非就绪态展示引导，就绪态仅保留轻标志与标题。 */
export function ChatEmptyState({
  isDesktop,
  runtimeStatus,
  runtimeLoading,
  runtimeError,
  sessionLoading,
  onOpenSettings,
}: ChatEmptyStateProps) {
  if (!isDesktop) {
    return (
      <div className="flex flex-1 flex-col items-center justify-center px-4 py-12 text-center @lg:px-6">
        <Monitor size={24} strokeWidth={1.6} aria-hidden className="text-fg-tertiary" />
        <h1 className="mt-3 text-heading text-fg">当前为浏览器预览模式</h1>
        <p role="status" className="mt-1.5 max-w-[380px] text-ui text-balance text-fg-secondary">
          对话与本地工具仅在桌面应用中可用
        </p>
        <Button variant="outline" size="md" className="mt-4 px-3.5" onClick={() => onOpenSettings("general")}>
          打开设置
        </Button>
      </div>
    );
  }

  if (runtimeLoading && !runtimeStatus) {
    return (
      <div className="flex flex-1 flex-col items-center justify-center px-4 py-12 text-center @lg:px-6">
        <MessageSquare size={24} strokeWidth={1.6} aria-hidden className="text-fg-tertiary" />
        <h1 className="mt-3 text-heading text-fg">正在连接桌面运行时</h1>
        <p role="status" className="mt-1.5 text-ui text-fg-secondary">
          正在读取模型配置与钥匙串状态
        </p>
      </div>
    );
  }

  if (sessionLoading) {
    return (
      <div className="flex flex-1 flex-col items-center justify-center px-4 py-12 text-center @lg:px-6">
        <MessageSquare size={24} strokeWidth={1.6} aria-hidden className="text-fg-tertiary" />
        <h1 className="mt-3 text-heading text-fg">正在加载会话</h1>
        <p role="status" className="mt-1.5 text-ui text-fg-secondary">
          正在从本地数据库读取历史消息
        </p>
      </div>
    );
  }

  if (runtimeError && !runtimeStatus) {
    return (
      <div className="flex flex-1 flex-col items-center justify-center px-4 py-12 text-center @lg:px-6">
        <MessageSquare size={24} strokeWidth={1.6} aria-hidden className="text-fg-tertiary" />
        <h1 className="mt-3 text-heading text-fg">无法读取运行时状态</h1>
        <div role="alert" className="mt-3 max-w-[440px] rounded-sm bg-danger-soft px-3 py-2 text-ui text-danger">
          {runtimeError.message}
        </div>
      </div>
    );
  }

  const activeProfile =
    runtimeStatus && runtimeStatus.activeProfileId
      ? (runtimeStatus.profiles.find((p) => p.id === runtimeStatus.activeProfileId) ?? null)
      : null;

  if (runtimeStatus && runtimeStatus.profiles.length === 0) {
    return (
      <div className="flex flex-1 flex-col items-center justify-center px-4 py-12 text-center @lg:px-6">
        <SlidersHorizontal size={24} strokeWidth={1.6} aria-hidden className="text-fg-tertiary" />
        <h1 className="mt-3 text-heading text-fg">尚未配置模型连接</h1>
        <p className="mt-1.5 max-w-[360px] text-ui text-balance text-fg-secondary">
          添加一个模型服务商即可开始对话
        </p>
        <Button variant="outline" size="md" className="mt-4 px-3.5" onClick={() => onOpenSettings("providers")}>
          前往设置
        </Button>
      </div>
    );
  }

  if (
    runtimeStatus &&
    runtimeStatus.defaultModelMode === "manual" &&
    runtimeStatus.defaultModel === null &&
    (!activeProfile || !runtimeStatus.activeModel)
  ) {
    return (
      <div className="flex flex-1 flex-col items-center justify-center px-4 py-12 text-center @lg:px-6">
        <SlidersHorizontal size={24} strokeWidth={1.6} aria-hidden className="text-fg-tertiary" />
        <h1 className="mt-3 text-heading text-fg">原指定的默认模型已失效</h1>
        <p className="mt-1.5 max-w-[360px] text-ui text-balance text-fg-secondary">
          请前往模型广场重新指定默认模型，或在下方模型选择器临时切换可用模型
        </p>
        <Button variant="outline" size="md" className="mt-4 px-3.5" onClick={() => onOpenSettings("providers")}>
          前往设置
        </Button>
      </div>
    );
  }

  if (runtimeStatus && (!activeProfile || !runtimeStatus.activeModel)) {
    return (
      <div className="flex flex-1 flex-col items-center justify-center px-4 py-12 text-center @lg:px-6">
        <SlidersHorizontal size={24} strokeWidth={1.6} aria-hidden className="text-fg-tertiary" />
        <h1 className="mt-3 text-heading text-fg">尚未选择可用模型</h1>
        <p className="mt-1.5 max-w-[360px] text-ui text-balance text-fg-secondary">
          {activeProfile
            ? `请为「${activeProfile.name}」同步或添加可用模型`
            : "请前往模型广场为服务商同步或添加可用模型"}
        </p>
        <Button variant="outline" size="md" className="mt-4 px-3.5" onClick={() => onOpenSettings("providers")}>
          前往设置
        </Button>
      </div>
    );
  }

  if (runtimeStatus && activeProfile && !activeProfile.apiKeyConfigured) {
    return (
      <div className="flex flex-1 flex-col items-center justify-center px-4 py-12 text-center @lg:px-6">
        <KeyRound size={24} strokeWidth={1.6} aria-hidden className="text-fg-tertiary" />
        <h1 className="mt-3 text-heading text-fg">尚未配置 API 密钥</h1>
        <p className="mt-1.5 max-w-[360px] text-ui text-balance text-fg-secondary">
          为「{activeProfile.name}」配置 API 密钥后即可对话
        </p>
        <Button variant="outline" size="md" className="mt-4 px-3.5" onClick={() => onOpenSettings("providers")}>
          前往设置
        </Button>
      </div>
    );
  }

  return (
    <div className="flex flex-1 flex-col items-center justify-center px-6 py-12 text-center">
      <span
        aria-hidden
        className="inline-flex size-10 items-center justify-center rounded-md border border-accent-border bg-accent-tint text-accent shadow-card"
      >
        <Terminal size={20} strokeWidth={1.7} />
      </span>
      <h1 className="mt-3 text-title text-fg">开始新对话</h1>
    </div>
  );
}
