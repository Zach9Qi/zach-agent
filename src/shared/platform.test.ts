import { describe, expect, it, vi } from "vitest";

import { detectFallbackPlatform } from "./platform";

describe("platform 纯函数", () => {
  it("detectFallbackPlatform 根据 navigator.userAgent 区分 macOS 与非 macOS 平台", () => {
    const uaSpy = vi.spyOn(window.navigator, "userAgent", "get");
    try {
      uaSpy.mockReturnValue("Mozilla/5.0 (Macintosh; Intel Mac OS X 14_5)");
      expect(detectFallbackPlatform()).toBe("macos");

      uaSpy.mockReturnValue("Mozilla/5.0 (Windows NT 10.0; Win64; x64)");
      expect(detectFallbackPlatform()).toBe("windows");
    } finally {
      uaSpy.mockRestore();
    }
  });
});
