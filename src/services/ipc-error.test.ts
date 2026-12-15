// @vitest-environment node
import { describe, expect, it } from "vitest";

import IPC_COMMON_DTS from "@/types/ipc-common.generated.ts?raw";

import { isIpcError, normalizeIpcError, previewRuntimeUnavailableError } from "./ipc-error";

describe("ipc-error：结构化 IPC 错误判定与规范化", () => {
  it("完整已知 IpcError 原样透传，非已知错误码 isIpcError 返回 false", () => {
    const structured = { code: "PROVIDER_ERROR", message: "上游超时", retryable: true } as const;
    expect(isIpcError(structured)).toBe(true);
    expect(normalizeIpcError(structured)).toEqual(structured);
    expect(isIpcError({ code: "FUTURE_CODE", message: "新错误", retryable: true })).toBe(false);
    expect(isIpcError(null)).toBe(false);
  });

  it("未知 code 或普通带 message 对象保留原始 message 与布尔 retryable，仅 code 回落 INTERNAL_ERROR", () => {
    expect(
      normalizeIpcError({ code: "RATE_LIMITED", message: "请求过于频繁，请稍后重试", retryable: true }),
    ).toEqual({
      code: "INTERNAL_ERROR",
      message: "请求过于频繁，请稍后重试",
      retryable: true,
    });

    // Tauri 插件或第三方抛出的普通对象（缺 code 与 retryable）保留原文，retryable 回落 false。
    expect(normalizeIpcError({ message: "目录选择对话框被系统取消" })).toEqual({
      code: "INTERNAL_ERROR",
      message: "目录选择对话框被系统取消",
      retryable: false,
    });

    // 已知 code 但缺 retryable 时保留已知 code 与原文。
    expect(normalizeIpcError({ code: "STORAGE_ERROR", message: "数据库只读" })).toEqual({
      code: "STORAGE_ERROR",
      message: "数据库只读",
      retryable: false,
    });
  });

  it("Error、非空字符串与非法/空消息兜底行为准确", () => {
    expect(normalizeIpcError(new Error("网络断开"))).toEqual({
      code: "INTERNAL_ERROR",
      message: "网络断开",
      retryable: false,
    });
    expect(normalizeIpcError(new Error(""))).toEqual({
      code: "INTERNAL_ERROR",
      message: "未知错误",
      retryable: false,
    });
    expect(normalizeIpcError("权限拒绝")).toEqual({
      code: "INTERNAL_ERROR",
      message: "权限拒绝",
      retryable: false,
    });
    expect(normalizeIpcError({ code: "UNKNOWN", message: "", retryable: true })).toEqual({
      code: "INTERNAL_ERROR",
      message: "发生未知错误",
      retryable: false,
    });
    expect(normalizeIpcError(null)).toEqual({
      code: "INTERNAL_ERROR",
      message: "发生未知错误",
      retryable: false,
    });
    expect(normalizeIpcError(42)).toEqual({
      code: "INTERNAL_ERROR",
      message: "发生未知错误",
      retryable: false,
    });
  });

  it("previewRuntimeUnavailableError 产出一致的预览不可用结构化错误，且 IPC_ERROR_CODES 覆盖全部 ts-rs 错误码", () => {
    expect(previewRuntimeUnavailableError("绑定本地工作区")).toEqual({
      code: "INTERNAL_ERROR",
      message: "当前为浏览器预览模式，绑定本地工作区仅在桌面应用中可用",
      retryable: false,
    });

    const block = /export type IpcErrorCode =([\s\S]*?);/.exec(IPC_COMMON_DTS)?.[1] ?? "";
    const generatedCodes = [...block.matchAll(/"([A-Z0-9_]+)"/g)].map((m) => m[1] ?? "");
    expect(generatedCodes.length).toBeGreaterThanOrEqual(8);
    for (const code of generatedCodes) {
      expect(isIpcError({ code, message: "msg", retryable: false }), code).toBe(true);
    }
  });

  it("isIpcError 与 normalizeIpcError 合法校验并透传 category 与 retryAfterMs", () => {
    const rateLimited = {
      code: "PROVIDER_ERROR",
      message: "限流",
      retryable: true,
      category: "rate_limited",
      retryAfterMs: 90_000,
    } as const;
    expect(isIpcError(rateLimited)).toBe(true);
    expect(normalizeIpcError(rateLimited)).toEqual(rateLimited);

    const authErr = {
      code: "MISSING_API_KEY",
      message: "未配置密钥",
      retryable: false,
      category: "auth",
    } as const;
    expect(isIpcError(authErr)).toBe(true);
    expect(normalizeIpcError(authErr)).toEqual(authErr);

    // 非法 category 或负数/NaN retryAfterMs：isIpcError 返回 false，normalizeIpcError 剥离非法字段
    expect(
      isIpcError({
        code: "PROVIDER_ERROR",
        message: "x",
        retryable: false,
        category: "bogus",
      }),
    ).toBe(false);
    expect(
      isIpcError({
        code: "PROVIDER_ERROR",
        message: "x",
        retryable: true,
        retryAfterMs: -10,
      }),
    ).toBe(false);
    expect(
      normalizeIpcError({
        code: "PROVIDER_ERROR",
        message: "保留消息",
        retryable: false,
        category: "bogus",
        retryAfterMs: Number.NaN,
      }),
    ).toEqual({
      code: "PROVIDER_ERROR",
      message: "保留消息",
      retryable: false,
    });
    expect(
      normalizeIpcError({
        code: "PROVIDER_ERROR",
        message: "欠费",
        category: "billing",
      }),
    ).toEqual({
      code: "PROVIDER_ERROR",
      message: "欠费",
      retryable: false,
      category: "billing",
    });

    const catBlock = /export type ErrorCategoryDto =([\s\S]*?);/.exec(IPC_COMMON_DTS)?.[1] ?? "";
    const generatedCategories = [...catBlock.matchAll(/"([a-z_]+)"/g)].map((m) => m[1] ?? "");
    expect(generatedCategories.length).toBe(6);
    for (const category of generatedCategories) {
      expect(
        isIpcError({ code: "PROVIDER_ERROR", message: "msg", retryable: false, category }),
        category,
      ).toBe(true);
    }
  });
});
