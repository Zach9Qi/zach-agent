import { KeyRound, MessageSquare, Monitor, SlidersHorizontal, Terminal } from "lucide-react";
import type { ReactNode } from "react";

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

export interface ChatReadyStartStageProps {
  activeModel: string | null | undefined;
  workspaceRoot: string | null;
  errorAlert: ReactNode;
  composer: ReactNode;
  onPickStarter: (prompt: string) => void;
}

const STARTER_PROMPTS: ReadonlyArray<{ title: string; subtitle: string; prompt: string }> = [
  {
    title: "审阅当前改动",
    subtitle: "检查分支 diff 中的边界风险与回归点",
    prompt: "请查看当前工作区的最新改动，指出潜在边界问题或回归风险。",
  },
  {
    title: "定位报错与失败测试",
    subtitle: "读取日志并提出最小修复方案",
    prompt: "请帮我定位当前项目的报错或失败测试，并给出最小可行修复方案。",
  },
  {
    title: "梳理模块调用链",
    subtitle: "快速阅读关键源码与数据流架构",
    prompt: "请阅读工作区核心目录结构，帮我梳理主要模块职责与调用链路。",
  },
];

function workspaceBasename(path: string): string {
  const normalized = path.replace(/[\\/]+$/, "");
  if (normalized.length === 0) return path;
  const parts = normalized.split(/[\\/]/);
  return parts[parts.length - 1] || path;
}

/** 非就绪态（浏览器预览、加载中、未配置服务商/模型/密钥或运行错误）的居中引导视图。 */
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
      <div className="flex flex-1 flex-col items-center justify-center px-6 py-12 text-center">
        <Monitor size={24} strokeWidth={1.6} aria-hidden className="text-fg-tertiary" />
        <h1 className="mt-3 text-heading text-fg">当前为浏览器预览模式</h1>
        <p role="status" className="mt-1.5 max-w-[380px] text-ui text-balance text-fg-secondary">
          对话与本地工具仅在桌面应用中可用
        </p>
        <Button variant="outline" className="mt-4 h-8 px-3.5" onClick={() => onOpenSettings("general")}>
          打开设置
        </Button>
      </div>
    );
  }

  if (runtimeLoading && !runtimeStatus) {
    return (
      <div className="flex flex-1 flex-col items-center justify-center px-6 py-12 text-center">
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
      <div className="flex flex-1 flex-col items-center justify-center px-6 py-12 text-center">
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
      <div className="flex flex-1 flex-col items-center justify-center px-6 py-12 text-center">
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

  if (runtimeStatus && (!activeProfile || runtimeStatus.profiles.length === 0)) {
    return (
      <div className="flex flex-1 flex-col items-center justify-center px-6 py-12 text-center">
        <SlidersHorizontal size={24} strokeWidth={1.6} aria-hidden className="text-fg-tertiary" />
        <h1 className="mt-3 text-heading text-fg">尚未配置模型连接</h1>
        <p className="mt-1.5 max-w-[360px] text-ui text-balance text-fg-secondary">
          添加一个模型服务商即可开始对话
        </p>
        <Button variant="outline" className="mt-4 h-8 px-3.5" onClick={() => onOpenSettings("providers")}>
          前往设置
        </Button>
      </div>
    );
  }

  if (runtimeStatus && activeProfile && !runtimeStatus.activeModel) {
    return (
      <div className="flex flex-1 flex-col items-center justify-center px-6 py-12 text-center">
        <SlidersHorizontal size={24} strokeWidth={1.6} aria-hidden className="text-fg-tertiary" />
        <h1 className="mt-3 text-heading text-fg">尚未选择可用模型</h1>
        <p className="mt-1.5 max-w-[360px] text-ui text-balance text-fg-secondary">
          请为「{activeProfile.name}」同步或添加可用模型
        </p>
        <Button variant="outline" className="mt-4 h-8 px-3.5" onClick={() => onOpenSettings("providers")}>
          前往设置
        </Button>
      </div>
    );
  }

  if (runtimeStatus && activeProfile && !activeProfile.apiKeyConfigured) {
    return (
      <div className="flex flex-1 flex-col items-center justify-center px-6 py-12 text-center">
        <KeyRound size={24} strokeWidth={1.6} aria-hidden className="text-fg-tertiary" />
        <h1 className="mt-3 text-heading text-fg">尚未配置 API 密钥</h1>
        <p className="mt-1.5 max-w-[360px] text-ui text-balance text-fg-secondary">
          为「{activeProfile.name}」配置 API 密钥后即可对话
        </p>
        <Button variant="outline" className="mt-4 h-8 px-3.5" onClick={() => onOpenSettings("providers")}>
          前往设置
        </Button>
      </div>
    );
  }

  return (
    <div className="flex flex-1 flex-col items-center justify-center px-6 py-12 text-center">
      <MessageSquare size={24} strokeWidth={1.6} aria-hidden className="text-fg-tertiary" />
      <h1 className="mt-3 text-heading text-fg">开始新对话</h1>
    </div>
  );
}

/** 就绪新会话居中聚焦启动台：将上下文锚点、悬浮输入舱与简洁工程起手卡片收敛至视觉重心，
 *  上方保留充足空间确保 ModelSwitcher / WorkspacePicker 向上弹层零裁切。 */
export function ChatReadyStartStage({
  activeModel,
  workspaceRoot,
  errorAlert,
  composer,
  onPickStarter,
}: ChatReadyStartStageProps) {
  return (
    <div className="flex flex-1 flex-col px-6">
      <div aria-hidden className="min-h-6 flex-[2.4]" />
      <div className="mx-auto w-full max-w-[840px] space-y-5">
        <div className="flex flex-col items-center text-center">
          <span
            aria-hidden
            className="inline-flex size-10 items-center justify-center rounded-md border border-accent-border bg-accent-tint text-accent shadow-card"
          >
            <Terminal size={20} strokeWidth={1.7} />
          </span>
          <h1 className="mt-3 text-title text-fg">开始新对话</h1>
          <p className="mt-1.5 flex flex-wrap items-center justify-center gap-x-2 gap-y-1 text-ui text-fg-secondary">
            <span>{activeModel}</span>
            {workspaceRoot && (
              <>
                <span aria-hidden>·</span>
                <span className="font-mono text-accent">{workspaceBasename(workspaceRoot)}</span>
              </>
            )}
          </p>
        </div>

        <div>
          {errorAlert}
          {composer}
        </div>

        <div className="grid grid-cols-1 gap-2.5 sm:grid-cols-3">
          {STARTER_PROMPTS.map((item) => (
            <button
              key={item.title}
              type="button"
              onClick={() => onPickStarter(item.prompt)}
              className="rounded-md bg-surface-raised px-3.5 py-2.5 text-left shadow-card transition-colors duration-140 ease-apple hover:bg-fill-hover focus-visible:ring-2 focus-visible:ring-accent focus-visible:outline-none"
            >
              <div className="truncate text-ui font-medium text-fg">{item.title}</div>
              <div className="mt-0.5 truncate text-meta text-fg-secondary">{item.subtitle}</div>
            </button>
          ))}
        </div>
      </div>
      <div aria-hidden className="min-h-6 flex-1" />
    </div>
  );
}
