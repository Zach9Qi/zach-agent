import { render, screen } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { describe, expect, it, vi } from "vitest";

import type { AppInfo } from "@/types/ipc-app-info";

import { AppInfoPanel } from "./AppInfoPanel";

const sample: AppInfo = { coreName: "agent-core", coreVersion: "0.1.0", shellVersion: "0.2.0" };

describe("AppInfoPanel", () => {
  it("app_info 调用失败时显示带原因的错误提示", async () => {
    render(<AppInfoPanel load={() => Promise.reject(new Error("IPC 通道未就绪"))} />);

    const alert = await screen.findByRole("alert");
    expect(alert).toHaveTextContent("无法读取版本信息");
    expect(alert).toHaveTextContent("IPC 通道未就绪");
    expect(screen.queryByText("0.1.0")).not.toBeInTheDocument();
  });

  it("Tauri 以字符串形式拒绝时也显示错误，而不是抛出未捕获异常", async () => {
    // Tauri command 返回 Err(String) 时，invoke 拒绝的值是字符串而不是 Error 实例。
    render(<AppInfoPanel load={() => Promise.reject("command app_info not allowed")} />);

    const alert = await screen.findByRole("alert");
    expect(alert).toHaveTextContent("command app_info not allowed");
  });

  it("加载中显示状态，成功后展示品牌头、运行环境键值与复制诊断信息按钮", async () => {
    const user = userEvent.setup({ delay: null });
    const writeText = vi.fn(async () => undefined);
    Object.defineProperty(navigator, "clipboard", {
      configurable: true,
      value: { writeText },
    });

    let resolve: (info: AppInfo) => void = () => undefined;
    const pending = new Promise<AppInfo>((r) => {
      resolve = r;
    });
    render(<AppInfoPanel load={() => pending} platform="windows" />);

    expect(screen.getByRole("status")).toHaveTextContent("正在读取版本信息");

    resolve(sample);

    expect(await screen.findByText("agent-core 0.1.0")).toBeInTheDocument();
    expect(screen.getByText("v0.2.0")).toBeInTheDocument();
    expect(screen.getByText("0.2.0")).toBeInTheDocument();
    expect(screen.getByText("Windows")).toBeInTheDocument();
    expect(screen.queryByRole("alert")).not.toBeInTheDocument();
    expect(screen.queryByRole("status")).not.toBeInTheDocument();

    await user.click(screen.getByRole("button", { name: "复制信息" }));
    expect(writeText).toHaveBeenCalledWith("zach-agent v0.2.0\nagent-core 0.1.0\n平台 Windows");
    expect(screen.getByRole("button", { name: "已复制" })).toBeInTheDocument();
  });

  it("浏览器预览模式（runtimeAvailable=false）跳过 IPC 并展示平静降级状态", () => {
    let called = false;
    render(
      <AppInfoPanel
        runtimeAvailable={false}
        load={() => {
          called = true;
          return Promise.resolve(sample);
        }}
      />,
    );

    expect(called).toBe(false);
    expect(screen.getByRole("status")).toHaveTextContent("浏览器预览模式未连接桌面端运行时");
    expect(screen.queryByRole("alert")).not.toBeInTheDocument();
  });

  it("navigator.clipboard 不可用或 writeText 拒绝时保持“复制信息”不伪报“已复制”", async () => {
    const user = userEvent.setup({ delay: null });
    const originalClipboard = navigator.clipboard;

    try {
      Object.defineProperty(navigator, "clipboard", {
        configurable: true,
        value: undefined,
      });

      const { unmount } = render(<AppInfoPanel load={() => Promise.resolve(sample)} />);
      const copyBtn = await screen.findByRole("button", { name: "复制信息" });
      await user.click(copyBtn);
      expect(screen.getByRole("button", { name: "复制信息" })).toBeInTheDocument();
      expect(screen.queryByRole("button", { name: "已复制" })).not.toBeInTheDocument();
      unmount();

      const writeText = vi.fn(() => Promise.reject(new Error("clipboard denied")));
      Object.defineProperty(navigator, "clipboard", {
        configurable: true,
        value: { writeText },
      });

      render(<AppInfoPanel load={() => Promise.resolve(sample)} />);
      const retryBtn = await screen.findByRole("button", { name: "复制信息" });
      await user.click(retryBtn);
      expect(writeText).toHaveBeenCalledOnce();
      expect(screen.getByRole("button", { name: "复制信息" })).toBeInTheDocument();
      expect(screen.queryByRole("button", { name: "已复制" })).not.toBeInTheDocument();
    } finally {
      Object.defineProperty(navigator, "clipboard", {
        configurable: true,
        value: originalClipboard,
      });
    }
  });
});
