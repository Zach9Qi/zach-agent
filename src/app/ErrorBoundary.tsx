import CircleAlert from "~icons/lucide/circle-alert";
import { Component, type ErrorInfo, type ReactNode } from "react";

import { Button } from "@/lib/ui/button";

export interface ErrorBoundaryProps {
  children: ReactNode;
  onError?: (error: Error, errorInfo: ErrorInfo) => void;
  onReset?: () => void;
  onReload?: () => void;
}

interface ErrorBoundaryState {
  hasError: boolean;
  errorMessage: string;
}

function formatCaughtErrorMessage(error: unknown): string {
  if (error instanceof Error) {
    const trimmed = error.message.trim();
    if (trimmed.length > 0) return trimmed;
  }
  if (typeof error === "string" && error.trim().length > 0) {
    return error.trim();
  }
  return "发生未知渲染异常";
}

// 应用顶层错误边界（T-116 / patterns.md 第 8 节）：
// 兜底渲染期未捕获异常，防止整窗白屏，提供原位恢复与整页重载两条清晰操作路径。
export class ErrorBoundary extends Component<ErrorBoundaryProps, ErrorBoundaryState> {
  override state: ErrorBoundaryState = {
    hasError: false,
    errorMessage: "",
  };

  static getDerivedStateFromError(error: unknown): ErrorBoundaryState {
    return {
      hasError: true,
      errorMessage: formatCaughtErrorMessage(error),
    };
  }

  override componentDidCatch(error: Error, errorInfo: ErrorInfo): void {
    this.props.onError?.(error, errorInfo);
  }

  private handleReset = (): void => {
    this.setState({ hasError: false, errorMessage: "" });
    this.props.onReset?.();
  };

  private handleReload = (): void => {
    if (this.props.onReload) {
      this.props.onReload();
      return;
    }
    window.location.reload();
  };

  override render(): ReactNode {
    if (!this.state.hasError) {
      return this.props.children;
    }

    return (
      <div className="flex min-h-screen w-full items-center justify-center bg-surface-canvas px-6 py-12 text-fg">
        <section
          aria-labelledby="app-error-boundary-title"
          className="flex w-full max-w-[440px] flex-col items-center text-center"
        >
          <CircleAlert size={24} strokeWidth={1.6} aria-hidden className="text-danger" />
          <h1 id="app-error-boundary-title" className="mt-3 text-heading text-fg">
            界面出现意外错误
          </h1>
          <p className="mt-1.5 text-ui text-fg-secondary">
            当前视图在渲染时发生异常，可尝试恢复或重新加载应用。
          </p>
          <p
            role="alert"
            className="mt-4 w-full rounded-sm bg-danger-soft px-3 py-2 text-left text-ui break-words text-danger"
          >
            {this.state.errorMessage}
          </p>
          <div className="mt-5 flex items-center justify-center gap-2">
            <Button variant="outline" size="md" onClick={this.handleReset}>
              尝试恢复
            </Button>
            <Button variant="ink" size="md" onClick={this.handleReload}>
              重新加载
            </Button>
          </div>
        </section>
      </div>
    );
  }
}
