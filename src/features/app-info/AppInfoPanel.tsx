import { useEffect, useState } from "react";

import { fetchAppInfo } from "@/services/app-info";
import type { AppInfo } from "@/types/app-info";

type LoadState =
  | { kind: "loading" }
  | { kind: "ready"; info: AppInfo }
  | { kind: "failed"; reason: string };

export interface AppInfoPanelProps {
  // 可注入，便于在没有 Tauri 运行时的测试环境里模拟成功和失败。
  load?: () => Promise<AppInfo>;
  // 浏览器预览模式传 false，避免触发无意义的 IPC 报错并在关于分组内展示平静降级说明。
  runtimeAvailable?: boolean;
}

// Tauri command 返回 Err 时 invoke 拒绝的是字符串，前端异常则是 Error，两种都要能显示。
function describeError(error: unknown): string {
  if (error instanceof Error) return error.message;
  if (typeof error === "string") return error;
  return "未知错误";
}

export function AppInfoPanel({ load = fetchAppInfo, runtimeAvailable = true }: AppInfoPanelProps) {
  const [state, setState] = useState<LoadState>({ kind: "loading" });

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

  if (!runtimeAvailable) {
    return (
      <p role="status" className="text-ui text-fg-secondary">
        浏览器预览模式未连接桌面端内核与壳层运行时
      </p>
    );
  }

  if (state.kind === "loading") {
    return (
      <p role="status" className="text-ui text-fg-secondary">
        正在读取版本信息
      </p>
    );
  }

  if (state.kind === "failed") {
    return (
      <div role="alert" className="rounded-sm bg-danger-soft px-3 py-2 text-ui text-danger">
        <p className="font-medium">无法读取版本信息</p>
        <p className="mt-1 text-fg-secondary">{state.reason}</p>
      </div>
    );
  }

  return (
    <dl className="space-y-1 text-ui text-fg-secondary">
      <dt className="sr-only">内核</dt>
      <dd>{`${state.info.coreName} ${state.info.coreVersion}`}</dd>
      <dt className="sr-only">桌面壳</dt>
      <dd>{`桌面壳 ${state.info.shellVersion}`}</dd>
    </dl>
  );
}
