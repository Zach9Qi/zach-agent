import { Check, Copy, Cpu, Layers, Monitor } from "lucide-react";
import { useEffect, useRef, useState } from "react";

import { Button } from "@/lib/ui/button";
import { SettingsGroup, SettingsRow } from "@/lib/ui/settings-group";
import { fetchAppInfo } from "@/services/app-info";
import type { AppInfo } from "@/types/app-info";
import type { Platform } from "@/types/ipc-common";

type LoadState =
  | { kind: "loading" }
  | { kind: "ready"; info: AppInfo }
  | { kind: "failed"; reason: string };

export interface AppInfoPanelProps {
  // 可注入，便于在没有 Tauri 运行时的测试环境里模拟成功和失败。
  load?: () => Promise<AppInfo>;
  // 浏览器预览模式传 false，避免触发无意义的 IPC 报错并展示平静降级说明。
  runtimeAvailable?: boolean;
  platform?: Platform | null;
}

const PLATFORM_LABELS: Record<Platform, string> = {
  macos: "macOS",
  windows: "Windows",
  linux: "Linux",
};

// Tauri command 返回 Err 时 invoke 拒绝的是字符串，前端异常则是 Error，两种都要能显示。
function describeError(error: unknown): string {
  if (error instanceof Error) return error.message;
  if (typeof error === "string") return error;
  return "未知错误";
}

function BrandMark() {
  return (
    <span
      aria-hidden
      className="flex size-10 shrink-0 items-center justify-center rounded-sm bg-ink text-on-ink"
    >
      <svg width="20" height="20" viewBox="0 0 20 20" fill="none">
        <path
          d="M4.75 5.5H15.25L5 14.5H15.25"
          stroke="currentColor"
          strokeWidth="1.9"
          strokeLinecap="round"
          strokeLinejoin="round"
        />
      </svg>
    </span>
  );
}

export function AppInfoPanel({
  load = fetchAppInfo,
  runtimeAvailable = true,
  platform = null,
}: AppInfoPanelProps) {
  const [state, setState] = useState<LoadState>({ kind: "loading" });
  const [copied, setCopied] = useState(false);
  const copyTimerRef = useRef<number | null>(null);

  useEffect(() => {
    return () => {
      if (copyTimerRef.current !== null) {
        window.clearTimeout(copyTimerRef.current);
      }
    };
  }, []);

  useEffect(() => {
    if (!runtimeAvailable) return;
    let active = true;
    load().then(
      (info) => {
        if (active) setState({ kind: "ready", info });
      },
      (error: unknown) => {
        if (active) setState({ kind: "failed", reason: describeError(error) });
      },
    );
    return () => {
      active = false;
    };
  }, [load, runtimeAvailable]);

  async function handleCopy(info: AppInfo) {
    if (typeof navigator.clipboard?.writeText !== "function") return;
    const lines = [
      `zach-agent v${info.shellVersion}`,
      `${info.coreName} ${info.coreVersion}`,
      ...(platform ? [`平台 ${PLATFORM_LABELS[platform]}`] : []),
    ];
    try {
      await navigator.clipboard.writeText(lines.join("\n"));
      setCopied(true);
      if (copyTimerRef.current !== null) {
        window.clearTimeout(copyTimerRef.current);
      }
      copyTimerRef.current = window.setTimeout(() => {
        setCopied(false);
      }, 1800);
    } catch {
      // 剪贴板不可用或被拒绝时保持原按钮状态，不伪报“已复制”。
    }
  }

  return (
    <div className="space-y-6">
      <div className="flex items-center justify-between gap-4 rounded-md border border-hairline bg-surface-subtle p-4">
        <div className="flex min-w-0 items-center gap-3.5">
          <BrandMark />
          <div className="min-w-0">
            <div className="flex items-center gap-2">
              <span className="truncate text-heading text-fg">zach-agent</span>
              {runtimeAvailable && state.kind === "ready" && (
                <span className="rounded-xs border border-hairline bg-surface-canvas px-1.5 py-0.5 font-mono text-meta text-fg-secondary tabular-nums">
                  v{state.info.shellVersion}
                </span>
              )}
            </div>
          </div>
        </div>
        {runtimeAvailable && state.kind === "ready" && (
          <Button
            variant="outline"
            size="md"
            className="shrink-0"
            onClick={() => void handleCopy(state.info)}
          >
            {copied ? (
              <>
                <Check size={14} strokeWidth={1.6} aria-hidden />
                <span>已复制</span>
              </>
            ) : (
              <>
                <Copy size={14} strokeWidth={1.6} aria-hidden />
                <span>复制信息</span>
              </>
            )}
          </Button>
        )}
      </div>

      {!runtimeAvailable ? (
        <div className="rounded-md border border-hairline bg-surface-subtle px-4 py-3">
          <p role="status" className="text-ui text-fg-secondary">
            浏览器预览模式未连接桌面端运行时
          </p>
        </div>
      ) : state.kind === "loading" ? (
        <div className="rounded-md border border-hairline bg-surface-subtle px-4 py-3">
          <p role="status" className="text-ui text-fg-secondary">
            正在读取版本信息
          </p>
        </div>
      ) : state.kind === "failed" ? (
        <div role="alert" className="rounded-sm bg-danger-soft px-3 py-2 text-ui text-danger">
          <p className="font-medium">无法读取版本信息</p>
          <p className="mt-1 text-fg-secondary">{state.reason}</p>
        </div>
      ) : (
        <SettingsGroup title="运行环境">
          <SettingsRow
            kind="action"
            label="内核"
            icon={<Cpu size={16} strokeWidth={1.6} aria-hidden />}
            control={() => (
              <span className="font-mono text-meta text-fg-secondary tabular-nums">
                {`${state.info.coreName} ${state.info.coreVersion}`}
              </span>
            )}
          />
          <SettingsRow
            kind="action"
            label="桌面壳"
            icon={<Layers size={16} strokeWidth={1.6} aria-hidden />}
            control={() => (
              <span className="font-mono text-meta text-fg-secondary tabular-nums">
                {state.info.shellVersion}
              </span>
            )}
          />
          {platform && (
            <SettingsRow
              kind="action"
              label="运行平台"
              icon={<Monitor size={16} strokeWidth={1.6} aria-hidden />}
              control={() => (
                <span className="text-ui text-fg-secondary">{PLATFORM_LABELS[platform]}</span>
              )}
            />
          )}
        </SettingsGroup>
      )}
    </div>
  );
}
