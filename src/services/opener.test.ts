import { afterEach, describe, expect, it, vi } from "vitest";

import { OPEN_URL_FAILED_MESSAGE, isExternalHttpUrl, normalizeExternalHttpUrl, openExternalUrl } from "./opener";

interface TauriTestWindow extends Window {
  isTauri?: boolean;
  __TAURI_INTERNALS__?: {
    invoke: (cmd: string, args?: unknown) => Promise<unknown>;
    metadata: {
      currentWindow: { label: string };
      currentWebview: { label: string; windowLabel: string };
    };
  };
}

function installDesktop(invoke: (cmd: string, args?: unknown) => Promise<unknown>) {
  const win = window as TauriTestWindow;
  win.isTauri = true;
  win.__TAURI_INTERNALS__ = {
    invoke,
    metadata: {
      currentWindow: { label: "main" },
      currentWebview: { label: "main", windowLabel: "main" },
    },
  };
}

afterEach(() => {
  const win = window as TauriTestWindow;
  delete win.isTauri;
  delete win.__TAURI_INTERNALS__;
});

describe("isExternalHttpUrl", () => {
  it("只放行 http 与 https 绝对地址", () => {
    expect(isExternalHttpUrl("https://example.com/x")).toBe(true);
    expect(isExternalHttpUrl("http://example.com")).toBe(true);
    expect(isExternalHttpUrl("HTTPS://EXAMPLE.COM/")).toBe(true);
    for (const href of [
      "javascript:alert(1)",
      "file:///etc/passwd",
      "data:text/html,<script>alert(1)</script>",
      "tauri://localhost/",
      "mailto:a@example.com",
      "http:example.com",
      "https:example.com/x",
      "/relative/path",
      "relative",
      "#anchor",
      "",
      null,
      undefined,
    ]) {
      expect(isExternalHttpUrl(href), String(href)).toBe(false);
    }
  });
});

describe("openExternalUrl", () => {
  it("桌面端只经 opener 插件调用一次 plugin:opener|open_url，不调用 window.open", async () => {
    const invoke = vi.fn().mockResolvedValue(undefined);
    installDesktop(invoke);
    const open = vi.spyOn(window, "open").mockReturnValue(null);

    await expect(openExternalUrl("https://example.com/x")).resolves.toEqual({ ok: true });

    expect(invoke).toHaveBeenCalledTimes(1);
    expect(invoke.mock.calls[0]?.[0]).toBe("plugin:opener|open_url");
    expect(invoke.mock.calls[0]?.[1]).toMatchObject({ url: "https://example.com/x" });
    expect(open).not.toHaveBeenCalled();
  });

  it("大写协议与首尾空白会规范化后再传给 opener 插件和 window.open，避免触发大小写敏感的 scope 拒绝", async () => {
    expect(normalizeExternalHttpUrl("  HTTPS://EXAMPLE.COM/Path?A=1  ")).toBe("https://example.com/Path?A=1");

    const invoke = vi.fn().mockResolvedValue(undefined);
    installDesktop(invoke);
    await expect(openExternalUrl("  HTTPS://EXAMPLE.COM/Path  ")).resolves.toEqual({ ok: true });
    expect(invoke).toHaveBeenCalledTimes(1);
    expect(invoke.mock.calls[0]?.[1]).toMatchObject({ url: "https://example.com/Path" });

    // 切回预览模式同样传规范化后的地址。
    const win = window as TauriTestWindow;
    delete win.isTauri;
    delete win.__TAURI_INTERNALS__;
    const open = vi.spyOn(window, "open").mockReturnValue(null);
    await expect(openExternalUrl("HTTP://EXAMPLE.COM/Path")).resolves.toEqual({ ok: true });
    expect(open).toHaveBeenCalledWith("http://example.com/Path", "_blank", "noopener,noreferrer");
  });

  it("浏览器预览模式调用 window.open(url, \"_blank\", \"noopener,noreferrer\")，返回 null 也视为成功", async () => {
    const open = vi.spyOn(window, "open").mockReturnValue(null);

    await expect(openExternalUrl("https://example.com/x")).resolves.toEqual({ ok: true });

    expect(open).toHaveBeenCalledTimes(1);
    expect(open).toHaveBeenCalledWith("https://example.com/x", "_blank", "noopener,noreferrer");
  });

  it("openUrl reject 时返回“无法打开链接”且不产生未处理的 rejection", async () => {
    // vitest 遇到未处理的 rejection 会让整轮测试失败；这里再挂 window 监听器显式断言。
    const unhandled = vi.fn();
    window.addEventListener("unhandledrejection", unhandled);
    try {
      const invoke = vi.fn().mockRejectedValue(new Error("url not allowed on the configured scope"));
      installDesktop(invoke);

      await expect(openExternalUrl("https://example.com/x")).resolves.toEqual({
        ok: false,
        message: OPEN_URL_FAILED_MESSAGE,
      });
      expect(OPEN_URL_FAILED_MESSAGE).toBe("无法打开链接");
      await new Promise((resolve) => setTimeout(resolve, 0));
      expect(unhandled).not.toHaveBeenCalled();
    } finally {
      window.removeEventListener("unhandledrejection", unhandled);
    }
  });

  it("window.open 抛错时同样返回失败结果", async () => {
    vi.spyOn(window, "open").mockImplementation(() => {
      throw new Error("blocked");
    });
    await expect(openExternalUrl("https://example.com/x")).resolves.toEqual({
      ok: false,
      message: OPEN_URL_FAILED_MESSAGE,
    });
  });

  it("非 http(s) 地址不调用插件也不调用 window.open", async () => {
    const invoke = vi.fn().mockResolvedValue(undefined);
    installDesktop(invoke);
    const open = vi.spyOn(window, "open").mockReturnValue(null);

    for (const href of [
      "javascript:alert(1)",
      "file:///etc/passwd",
      "tauri://localhost/",
      "mailto:a@b.c",
      "http:example.com",
    ]) {
      await expect(openExternalUrl(href)).resolves.toEqual({ ok: false, message: OPEN_URL_FAILED_MESSAGE });
    }
    expect(invoke).not.toHaveBeenCalled();
    expect(open).not.toHaveBeenCalled();
  });
});
