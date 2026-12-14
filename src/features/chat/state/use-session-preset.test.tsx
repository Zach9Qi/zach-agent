import { act, renderHook } from "@testing-library/react";
import { afterEach, describe, expect, it, vi } from "vitest";

import type { SessionSummaryDto } from "@/types/ipc-chat";
import type { ListPresetsResultDto, PresetSummaryDto } from "@/types/ipc-prompts";

import { createChatCoordinator } from "./chat-coordinator";
import { useSessionPreset } from "./use-session-preset";

const listPresetsMock = vi.fn<() => Promise<ListPresetsResultDto>>();
const setSessionPresetMock = vi.fn();

vi.mock("@/services/prompts", () => ({
  listPresets: () => listPresetsMock(),
  setSessionPreset: (...args: unknown[]) => setSessionPresetMock(...args),
}));

function makePreset(overrides: Partial<PresetSummaryDto> & { id: string; name: string }): PresetSummaryDto {
  const scope = overrides.scope ?? "builtin";
  return {
    description: `${overrides.name} 说明`,
    scope,
    readonly: scope === "builtin",
    ...overrides,
  };
}

function makeSession(overrides?: Partial<SessionSummaryDto>): SessionSummaryDto {
  return {
    id: "sess-1",
    title: "测试会话",
    approvalMode: "auto_edit",
    presetId: "code-assistant",
    createdAtMs: 1000,
    updatedAtMs: 1000,
    isActive: false,
    ...overrides,
  };
}

const CODE_ASSISTANT = makePreset({
  id: "code-assistant",
  name: "编程助手",
  description: "面向仓库读写与重构",
  scope: "builtin",
  defaultApprovalMode: "auto_edit",
  defaultModel: "claude-sonnet-4-5",
  defaultReasoningEffort: "high",
});

const REVIEWER_PRESET = makePreset({
  id: "strict-reviewer",
  name: "严格审校",
  description: "只读审校模式",
  scope: "global",
  defaultApprovalMode: "read_only",
  defaultModel: "claude-opus-4-1",
  defaultReasoningEffort: "medium",
});

afterEach(() => {
  listPresetsMock.mockReset();
  setSessionPresetMock.mockReset();
});

describe("useSessionPreset 会话预设状态与持久化", () => {
  it("冷启动读取 listPresets 并应用 defaultPresetId，新草稿切换不调 IPC 且触发建议默认项", async () => {
    listPresetsMock.mockResolvedValueOnce({
      presets: [CODE_ASSISTANT, REVIEWER_PRESET],
      defaultPresetId: "code-assistant",
    });
    const coord = createChatCoordinator();
    const onPersisted = vi.fn();
    const onApplyDefaults = vi.fn();

    const { result } = renderHook(() =>
      useSessionPreset({
        isDesktop: true,
        sessions: [],
        activeSessionId: null,
        coord,
        onPresetPersisted: onPersisted,
        onApplyDraftPresetDefaults: onApplyDefaults,
      }),
    );

    await act(async () => {
      await Promise.resolve();
    });

    expect(result.current.presets).toEqual([CODE_ASSISTANT, REVIEWER_PRESET]);
    expect(result.current.defaultPresetId).toBe("code-assistant");
    expect(result.current.presetId).toBe("code-assistant");
    expect(result.current.getPendingNewPresetId()).toBe("code-assistant");
    expect(onApplyDefaults).toHaveBeenCalledWith(CODE_ASSISTANT, "init");

    // 草稿切换到严格审校：仅更新本地草稿并传入建议默认项，不调用 setSessionPreset
    let ok = false;
    await act(async () => {
      ok = await result.current.onSelect("strict-reviewer");
    });
    expect(ok).toBe(true);
    expect(result.current.presetId).toBe("strict-reviewer");
    expect(result.current.getPendingNewPresetId()).toBe("strict-reviewer");
    expect(setSessionPresetMock).not.toHaveBeenCalled();
    expect(onApplyDefaults).toHaveBeenLastCalledWith(REVIEWER_PRESET, "user_select");

    // 显式切回通用（null）
    await act(async () => {
      ok = await result.current.onSelect(null);
    });
    expect(ok).toBe(true);
    expect(result.current.presetId).toBeNull();
    expect(result.current.getPendingNewPresetId()).toBeNull();
    expect(onApplyDefaults).toHaveBeenLastCalledWith(null, "user_select");

    // resetPendingPreset 回落到 defaultPresetId
    act(() => {
      result.current.resetPendingPreset();
    });
    expect(result.current.presetId).toBe("code-assistant");
    expect(result.current.getPendingNewPresetId()).toBe("code-assistant");
  });

  it("已有空闲会话切换调用 setSessionPreset；失败保留原值并记录错误，运行态禁止切换", async () => {
    listPresetsMock.mockResolvedValueOnce({
      presets: [CODE_ASSISTANT, REVIEWER_PRESET],
      defaultPresetId: "code-assistant",
    });
    const coord = createChatCoordinator();
    coord.beginSelectSession("sess-1");
    const updatedSession = makeSession({ id: "sess-1", presetId: "strict-reviewer" });
    setSessionPresetMock.mockResolvedValueOnce(updatedSession);
    const onPersisted = vi.fn();

    let sessions = [makeSession({ id: "sess-1", presetId: "code-assistant" })];
    const { result, rerender } = renderHook(
      ({ activeSessionId, list }: { activeSessionId: string | null; list: SessionSummaryDto[] }) =>
        useSessionPreset({
          isDesktop: true,
          sessions: list,
          activeSessionId,
          coord,
          onPresetPersisted: onPersisted,
        }),
      { initialProps: { activeSessionId: "sess-1" as string | null, list: sessions } },
    );

    await act(async () => {
      await Promise.resolve();
    });
    expect(result.current.presetId).toBe("code-assistant");

    let ok = false;
    await act(async () => {
      ok = await result.current.onSelect("strict-reviewer");
    });
    expect(ok).toBe(true);
    expect(setSessionPresetMock).toHaveBeenCalledWith({
      sessionId: "sess-1",
      presetId: "strict-reviewer",
    });
    expect(onPersisted).toHaveBeenCalledWith(updatedSession);

    sessions = [updatedSession];
    rerender({ activeSessionId: "sess-1", list: sessions });
    expect(result.current.presetId).toBe("strict-reviewer");

    // 后端失败时不修改 sessions 中已持久化 presetId，且暴露错误
    setSessionPresetMock.mockRejectedValueOnce({
      code: "INVALID_INPUT",
      message: "预设不存在",
      retryable: false,
    });
    await act(async () => {
      ok = await result.current.onSelect("code-assistant");
    });
    expect(ok).toBe(false);
    expect(result.current.presetId).toBe("strict-reviewer");
    expect(result.current.error?.message).toBe("预设不存在");

    // 运行态/压缩态下禁止发起切换
    coord.tryBeginCompaction("sess-1");
    await act(async () => {
      ok = await result.current.onSelect(null);
    });
    expect(ok).toBe(false);
    expect(setSessionPresetMock).toHaveBeenCalledTimes(2);
    coord.finishCompaction("sess-1", false);
  });

  it("非桌面预览模式不发起 listPresets 请求且允许刷新重试恢复", async () => {
    const coord = createChatCoordinator();
    const { result: previewResult } = renderHook(() =>
      useSessionPreset({
        isDesktop: false,
        sessions: [],
        activeSessionId: null,
        coord,
        onPresetPersisted: vi.fn(),
      }),
    );
    expect(listPresetsMock).not.toHaveBeenCalled();
    expect(previewResult.current.presetsLoading).toBe(false);

    // 桌面模式下首次失败后，调用 refreshPresets 可恢复列表
    listPresetsMock.mockRejectedValueOnce({
      code: "INTERNAL_ERROR",
      message: "目录扫描失败",
      retryable: true,
    });
    const { result } = renderHook(() =>
      useSessionPreset({
        isDesktop: true,
        sessions: [],
        activeSessionId: null,
        coord,
        onPresetPersisted: vi.fn(),
      }),
    );
    await act(async () => {
      await Promise.resolve();
    });
    expect(result.current.presetsError?.message).toBe("目录扫描失败");

    listPresetsMock.mockResolvedValueOnce({
      presets: [CODE_ASSISTANT],
      defaultPresetId: "code-assistant",
    });
    await act(async () => {
      result.current.refreshPresets();
      await Promise.resolve();
    });
    expect(result.current.presetsError).toBeNull();
    expect(result.current.presets).toEqual([CODE_ASSISTANT]);
    expect(result.current.presetId).toBe("code-assistant");
  });
});
