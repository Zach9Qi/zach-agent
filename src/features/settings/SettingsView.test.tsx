import { render, screen } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { describe, expect, it, vi } from "vitest";

import type { RuntimeStatusDto, SaveConnectionConfigInput } from "@/types/chat";

import { SettingsView } from "./SettingsView";

const baseStatus: RuntimeStatusDto = {
  platform: "windows",
  provider: "anthropic",
  model: "claude-sonnet-4-5",
  baseUrl: "https://api.anthropic.com",
  authMode: "api_key",
  apiKeyConfigured: true,
};

describe("SettingsView 最小设置视图", () => {
  it("支持切换外观偏好并经 slot 渲染关于诊断内容", async () => {
    const onThemeChange = vi.fn();
    render(
      <SettingsView
        theme="system"
        onThemeChange={onThemeChange}
        isDesktop
        runtimeStatus={baseStatus}
        onSaveConfig={vi.fn().mockResolvedValue(undefined)}
        aboutSlot={<p>版本槽位内容</p>}
      />,
    );

    const select = screen.getByRole("combobox", { name: "主题外观" });
    await userEvent.selectOptions(select, "dark");
    expect(onThemeChange).toHaveBeenCalledWith("dark");
    expect(screen.getByText("版本槽位内容")).toBeInTheDocument();
  });

  it("留空 API 密钥提交时不传 apiKey 字段，传入新密钥保存后立即清空密码框", async () => {
    const submitted: SaveConnectionConfigInput[] = [];
    const onSaveConfig = vi.fn(async (input: SaveConnectionConfigInput) => {
      submitted.push(input);
    });

    render(
      <SettingsView
        theme="light"
        onThemeChange={vi.fn()}
        isDesktop
        runtimeStatus={baseStatus}
        onSaveConfig={onSaveConfig}
        aboutSlot={null}
      />,
    );

    await userEvent.click(screen.getByRole("button", { name: "保存配置" }));
    expect(submitted).toHaveLength(1);
    expect("apiKey" in (submitted[0] ?? {})).toBe(false);

    const keyInput = screen.getByLabelText("API 密钥") as HTMLInputElement;
    await userEvent.type(keyInput, "sk-ant-new-secret-999");
    await userEvent.click(screen.getByRole("button", { name: "保存配置" }));

    expect(submitted[1]?.apiKey).toBe("sk-ant-new-secret-999");
    expect(keyInput.value).toBe("");
    expect(screen.getByRole("status")).toHaveTextContent("配置已保存");
  });

  it("保存报错时内联展示 role=alert 且不损坏既有钥匙串状态指示", async () => {
    const onSaveConfig = vi.fn().mockRejectedValue({
      code: "INVALID_INPUT",
      message: "baseUrl 仅允许 http:// 或 https:// 协议",
      retryable: false,
    });

    render(
      <SettingsView
        theme="light"
        onThemeChange={vi.fn()}
        isDesktop
        runtimeStatus={baseStatus}
        onSaveConfig={onSaveConfig}
        aboutSlot={null}
      />,
    );

    const urlInput = screen.getByLabelText("Base URL");
    await userEvent.clear(urlInput);
    await userEvent.type(urlInput, "file:///etc/passwd");
    await userEvent.click(screen.getByRole("button", { name: "保存配置" }));

    const alert = await screen.findByRole("alert");
    expect(alert).toHaveTextContent("baseUrl 仅允许 http:// 或 https:// 协议");
    expect(alert).toHaveClass("bg-danger-soft", "text-danger", "text-ui", "rounded-sm");
    expect(screen.getByText("已存入系统钥匙串")).toBeInTheDocument();
  });

  it("点击清除密钥仅传 clearApiKey 而不带 apiKey", async () => {
    const onSaveConfig = vi.fn().mockResolvedValue(undefined);
    render(
      <SettingsView
        theme="light"
        onThemeChange={vi.fn()}
        isDesktop
        runtimeStatus={baseStatus}
        onSaveConfig={onSaveConfig}
        aboutSlot={null}
      />,
    );

    await userEvent.click(screen.getByRole("button", { name: "清除密钥" }));
    expect(onSaveConfig).toHaveBeenCalledWith({
      model: "claude-sonnet-4-5",
      baseUrl: "https://api.anthropic.com",
      authMode: "api_key",
      clearApiKey: true,
    });
  });

  it("桌面端运行时状态加载中或读取失败时禁用配置编辑与保存并展示错误提示", () => {
    const { rerender } = render(
      <SettingsView
        theme="system"
        onThemeChange={vi.fn()}
        isDesktop
        runtimeStatus={null}
        runtimeLoading
        runtimeError={null}
        onSaveConfig={vi.fn().mockResolvedValue(undefined)}
        aboutSlot={null}
      />,
    );

    expect(screen.getByText("正在读取系统钥匙串状态")).toBeInTheDocument();
    expect(screen.getByLabelText("模型名称")).toBeDisabled();
    expect(screen.getByRole("button", { name: "保存配置" })).toBeDisabled();

    rerender(
      <SettingsView
        theme="system"
        onThemeChange={vi.fn()}
        isDesktop
        runtimeStatus={null}
        runtimeLoading={false}
        runtimeError={{
          code: "STORAGE_ERROR",
          message: "connection.json 权限不足",
          retryable: false,
        }}
        onSaveConfig={vi.fn().mockResolvedValue(undefined)}
        aboutSlot={null}
      />,
    );

    expect(screen.getByRole("alert")).toHaveTextContent("无法读取运行时配置：connection.json 权限不足");
    expect(screen.queryByText("正在读取系统钥匙串状态")).not.toBeInTheDocument();
    expect(screen.getByLabelText("Base URL")).toBeDisabled();
    expect(screen.getByRole("button", { name: "保存配置" })).toBeDisabled();
  });
});
