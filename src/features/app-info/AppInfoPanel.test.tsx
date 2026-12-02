import { render, screen } from "@testing-library/react";
import { describe, expect, it } from "vitest";

import type { AppInfo } from "@/types/app-info";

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

  it("加载中显示状态，成功后分别展示内核与壳层版本", async () => {
    let resolve: (info: AppInfo) => void = () => undefined;
    const pending = new Promise<AppInfo>((r) => {
      resolve = r;
    });
    render(<AppInfoPanel load={() => pending} />);

    expect(screen.getByRole("status")).toHaveTextContent("正在读取版本信息");

    resolve(sample);

    expect(await screen.findByText("agent-core 0.1.0")).toBeInTheDocument();
    expect(screen.getByText("桌面壳 0.2.0")).toBeInTheDocument();
    expect(screen.queryByRole("alert")).not.toBeInTheDocument();
    expect(screen.queryByRole("status")).not.toBeInTheDocument();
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
    expect(screen.getByRole("status")).toHaveTextContent("浏览器预览模式未连接桌面端内核与壳层运行时");
    expect(screen.queryByRole("alert")).not.toBeInTheDocument();
  });
});
