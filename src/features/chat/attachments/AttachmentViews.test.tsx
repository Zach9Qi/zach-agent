import { act, render, screen, waitFor } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { afterEach, describe, expect, it, vi } from "vitest";

import { getAttachmentData } from "@/services/chat";
import type { SessionAttachmentDto } from "@/types/ipc-chat";

import { AttachmentProvider, MessageAttachments } from "./AttachmentViews";

vi.mock("@/services/chat", () => ({
  getAttachmentData: vi.fn(),
}));

const SAMPLE_DATA_URL =
  "data:image/png;base64,iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAQAAAC1HAwCAAAAC0lEQVR42mP8/x8AAwMCAO+X2dIAAAAASUVORK5CYII=";

function makeAttachment(idx: number): SessionAttachmentDto {
  return {
    id: `att-${idx}`,
    seqNo: idx + 1,
    messageSeq: 0,
    filename: `shot-${idx}.png`,
    mediaType: "image/png",
    byteSize: 1024,
    width: 100,
    height: 100,
    createdAtMs: 1_700_000_000_000,
  };
}

afterEach(() => {
  vi.unstubAllGlobals();
  vi.clearAllMocks();
});

describe("AttachmentProvider 缩略图缓存淘汰与重新拉取", () => {
  it("超过 64 张图片被 LRU 淘汰后，重新进入视口会重新拉取缩略图且不触发死循环", async () => {
    const observers = new Map<Element, (entries: IntersectionObserverEntry[]) => void>();
    class MockIntersectionObserver {
      private cb: (entries: IntersectionObserverEntry[]) => void;
      constructor(cb: (entries: IntersectionObserverEntry[]) => void) {
        this.cb = cb;
      }
      observe(el: Element) {
        observers.set(el, this.cb);
      }
      disconnect() {}
      unobserve() {}
      takeRecords() {
        return [];
      }
    }
    vi.stubGlobal("IntersectionObserver", MockIntersectionObserver);

    const mockedGet = vi.mocked(getAttachmentData);
    mockedGet.mockResolvedValue({ status: "active", dataUrl: SAMPLE_DATA_URL });

    const attachments = Array.from({ length: 65 }, (_, i) => makeAttachment(i));
    render(
      <AttachmentProvider
        sessionId="sess-lru"
        messages={[{ id: "u1", role: "user", content: "图集", createdAtMs: 1, attachments }]}
      >
        <MessageAttachments attachments={attachments} />
      </AttachmentProvider>,
    );

    const firstBtn = screen.getByRole("button", { name: "查看图片 #1 shot-0.png" });
    const triggerVisible = (el: Element, isIntersecting: boolean) => {
      const cb = observers.get(el);
      cb?.([{ target: el, isIntersecting } as IntersectionObserverEntry]);
    };

    // 1. 第 1 张进入视口加载并显示图片，随后滚出视口
    act(() => triggerVisible(firstBtn, true));
    await waitFor(() => expect(screen.getByRole("img", { name: "shot-0.png" })).toBeInTheDocument());
    act(() => triggerVisible(firstBtn, false));

    // 2. 其余 64 张依次进入视口加载，将第 1 张从 64 槽缓存淘汰
    for (let i = 1; i < 65; i += 1) {
      const btn = screen.getByRole("button", { name: `查看图片 #${i + 1} shot-${i}.png` });
      act(() => triggerVisible(btn, true));
    }
    await waitFor(() => expect(screen.queryByRole("img", { name: "shot-0.png" })).toBeNull());
    const callsBeforeReenter = mockedGet.mock.calls.filter(([req]) => req.attachmentId === "att-0").length;
    expect(callsBeforeReenter).toBe(1);

    // 3. 第 1 张重新滚入视口时自动重新拉取并恢复显示，且不会与邻项循环淘汰
    act(() => triggerVisible(firstBtn, true));
    await waitFor(() => expect(screen.getByRole("img", { name: "shot-0.png" })).toBeInTheDocument());
    expect(mockedGet.mock.calls.filter(([req]) => req.attachmentId === "att-0")).toHaveLength(2);
  });

  it("全部同屏可见时被淘汰项不死循环，悬停时可按需重新拉取", async () => {
    const user = userEvent.setup({ delay: null });
    const mockedGet = vi.mocked(getAttachmentData);
    mockedGet.mockResolvedValue({ status: "active", dataUrl: SAMPLE_DATA_URL });

    const attachments = Array.from({ length: 65 }, (_, i) => makeAttachment(i));
    render(
      <AttachmentProvider
        sessionId="sess-hover"
        messages={[{ id: "u1", role: "user", content: "同屏图集", createdAtMs: 1, attachments }]}
      >
        <MessageAttachments attachments={attachments} />
      </AttachmentProvider>,
    );

    await waitFor(() => expect(screen.getAllByRole("img")).toHaveLength(64));
    expect(screen.queryByRole("img", { name: "shot-0.png" })).toBeNull();
    expect(mockedGet.mock.calls.filter(([req]) => req.attachmentId === "att-0")).toHaveLength(1);

    await user.hover(screen.getByRole("button", { name: "查看图片 #1 shot-0.png" }));
    await waitFor(() => expect(screen.getByRole("img", { name: "shot-0.png" })).toBeInTheDocument());
    expect(mockedGet.mock.calls.filter(([req]) => req.attachmentId === "att-0")).toHaveLength(2);
  });
});
