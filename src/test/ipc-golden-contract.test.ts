import { afterEach, describe, expect, it, vi } from "vitest";

import {
  deleteSession,
  getSessionDetail,
  listSessions,
  renameSession,
} from "@/services/chat";
import type {
  DeleteSessionAck,
  RenameSessionInput,
  SessionDetailDto,
  SessionIdInput,
  SessionSummaryDto,
} from "@/types/chat";

import GOLDEN from "./fixtures/session-ipc-golden.json";

interface TauriTestWindow extends Window {
  isTauri?: boolean;
  __TAURI_INTERNALS__?: {
    invoke: (cmd: string, args?: Record<string, unknown>) => Promise<unknown>;
    metadata: {
      currentWindow: { label: string };
      currentWebview: { label: string; windowLabel: string };
    };
  };
}

afterEach(() => {
  const win = window as TauriTestWindow;
  delete win.isTauri;
  delete win.__TAURI_INTERNALS__;
});

describe("双端黄金 DTO 契约对齐（共享 src/test/fixtures/session-ipc-golden.json）", () => {
  it("前端服务层按黄金 JSON 精确往返解析 4 个会话管理命令", async () => {
    const invoke = vi.fn(async (cmd: string, args?: Record<string, unknown>) => {
      switch (cmd) {
        case "list_sessions":
          return [GOLDEN.sessionSummary, GOLDEN.sessionSummaryWithoutModel];
        case "get_session_detail":
          expect(args).toEqual({ input: GOLDEN.sessionIdInput });
          return GOLDEN.sessionDetail;
        case "rename_session":
          expect(args).toEqual({ input: GOLDEN.renameSessionInput });
          return GOLDEN.sessionSummary;
        case "delete_session":
          expect(args).toEqual({ input: GOLDEN.sessionIdInput });
          return GOLDEN.deleteSessionAck;
        default:
          throw new Error(`未预期命令: ${cmd}`);
      }
    });

    const win = window as TauriTestWindow;
    win.isTauri = true;
    win.__TAURI_INTERNALS__ = {
      invoke,
      metadata: {
        currentWindow: { label: "main" },
        currentWebview: { label: "main", windowLabel: "main" },
      },
    };

    const list: SessionSummaryDto[] = await listSessions();
    expect(list).toHaveLength(2);
    expect(list[0]).toEqual(GOLDEN.sessionSummary);
    expect(list[1]).toEqual(GOLDEN.sessionSummaryWithoutModel);
    expect("model" in (list[1] ?? {})).toBe(false);

    const sidInput: SessionIdInput = GOLDEN.sessionIdInput;
    const detail: SessionDetailDto = await getSessionDetail(sidInput);
    expect(detail).toEqual(GOLDEN.sessionDetail);
    expect(detail.messages).toHaveLength(2);
    expect(detail.messages[0]?.role).toBe("user");
    expect("status" in (detail.messages[0] ?? {})).toBe(false);
    expect(detail.messages[1]?.role).toBe("assistant");
    expect(detail.messages[1]?.status).toBe("completed");
    expect(JSON.stringify(detail)).not.toMatch(/"role":"tool"|opaque/);

    const renameInput: RenameSessionInput = GOLDEN.renameSessionInput;
    const renamed: SessionSummaryDto = await renameSession(renameInput);
    expect(renamed).toEqual(GOLDEN.sessionSummary);

    const ack: DeleteSessionAck = await deleteSession(sidInput);
    expect(ack).toEqual(GOLDEN.deleteSessionAck);
  });
});
