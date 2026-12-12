import { cleanup, render, screen } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { afterEach, describe, expect, it, vi } from "vitest";

import { ErrorBoundary } from "./ErrorBoundary";

afterEach(cleanup);

function CrashingChild({
  shouldThrow,
  message,
}: {
  shouldThrow: boolean;
  message?: string;
}) {
  if (shouldThrow) {
    throw new Error(message ?? "渲染期测试异常");
  }
  return <main>工作台内容正常</main>;
}

describe("ErrorBoundary 应用顶层错误边界", () => {
  it("子组件正常时透明渲染内容，不出现错误告警", () => {
    render(
      <ErrorBoundary>
        <CrashingChild shouldThrow={false} />
      </ErrorBoundary>,
    );

    expect(screen.getByText("工作台内容正常")).toBeVisible();
    expect(screen.queryByRole("alert")).toBeNull();
  });

  it("捕获子组件渲染异常后展示中文错误提示与原因，支持尝试恢复与重新加载操作", async () => {
    const user = userEvent.setup({ delay: null });
    const consoleErrorSpy = vi.spyOn(console, "error").mockImplementation(() => undefined);
    const onError = vi.fn();
    const onReset = vi.fn();
    const onReload = vi.fn();

    try {
      let broken = true;
      function ToggleableChild() {
        return <CrashingChild shouldThrow={broken} message="状态树字段缺失" />;
      }

      render(
        <ErrorBoundary onError={onError} onReset={onReset} onReload={onReload}>
          <ToggleableChild />
        </ErrorBoundary>,
      );

      expect(screen.getByRole("heading", { level: 1, name: "界面出现意外错误" })).toBeVisible();
      expect(screen.getByRole("alert")).toHaveTextContent("状态树字段缺失");
      expect(onError).toHaveBeenCalledTimes(1);
      expect(onError.mock.calls[0]?.[0]).toBeInstanceOf(Error);

      // 点击「重新加载」触发重载回调。
      await user.click(screen.getByRole("button", { name: "重新加载" }));
      expect(onReload).toHaveBeenCalledTimes(1);

      // 故障修复后点击「尝试恢复」重置错误态并恢复渲染正常子树。
      broken = false;
      await user.click(screen.getByRole("button", { name: "尝试恢复" }));
      expect(onReset).toHaveBeenCalledTimes(1);
      expect(screen.getByText("工作台内容正常")).toBeVisible();
      expect(screen.queryByRole("alert")).toBeNull();
    } finally {
      consoleErrorSpy.mockRestore();
    }
  });

  it("捕获空消息 Error 时回退展示中文兜底说明", () => {
    const consoleErrorSpy = vi.spyOn(console, "error").mockImplementation(() => undefined);
    try {
      render(
        <ErrorBoundary>
          <CrashingChild shouldThrow message="   " />
        </ErrorBoundary>,
      );

      expect(screen.getByRole("alert")).toHaveTextContent("发生未知渲染异常");
    } finally {
      consoleErrorSpy.mockRestore();
    }
  });
});
