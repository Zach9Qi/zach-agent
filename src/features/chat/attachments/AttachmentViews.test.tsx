import { fireEvent, render, screen, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { afterEach, describe, expect, it } from "vitest";

import type { SessionAttachmentDto } from "@/types/ipc-chat";

import { AttachmentProvider, MessageAttachments } from "./AttachmentViews";
import { useAttachmentUi } from "./use-composer-attachments";

type TauriConvertWindow = Window & {
  isTauri?: boolean;
  __TAURI_INTERNALS__?: {
    convertFileSrc: (filePath: string, protocol?: string) => string;
  };
};

function installDesktopConvertSrc() {
  const win = window as TauriConvertWindow;
  win.isTauri = true;
  win.__TAURI_INTERNALS__ = {
    convertFileSrc: (filePath: string, protocol = "asset") => `http://${protocol}.localhost/${filePath}`,
  };
}

function makeAttachment(idx: number, overrides?: Partial<SessionAttachmentDto>): SessionAttachmentDto {
  const hex = idx.toString(16).padStart(2, "0");
  return {
    sha256: `${hex}`.repeat(32),
    mediaType: "image/png",
    byteSize: 1024,
    width: 100,
    height: 100,
    ...overrides,
  };
}

function ToolImageTriggerProbe({ url, title }: { url: string; title: string }) {
  const { openLightbox } = useAttachmentUi();
  return (
    <button type="button" onClick={() => openLightbox({ url, title, alt: title })}>
      {`打开工具图：${title}`}
    </button>
  );
}

afterEach(() => {
  const win = window as TauriConvertWindow;
  delete win.isTauri;
  delete win.__TAURI_INTERNALS__;
});

describe("AttachmentProvider 与 MessageAttachments（attachment:// 直连）", () => {
  it("直接经 attachmentUrl 懒加载原图，支持多图同屏渲染与极简灯箱交互", async () => {
    installDesktopConvertSrc();
    const user = userEvent.setup({ delay: null });
    const attachments = Array.from({ length: 70 }, (_, i) => makeAttachment(i));

    render(
      <AttachmentProvider sessionId="sess-direct">
        <MessageAttachments attachments={attachments} />
      </AttachmentProvider>,
    );

    const imgs = screen.getAllByRole("img");
    expect(imgs).toHaveLength(70);
    expect(imgs[0]).toHaveAttribute("src", `http://attachment.localhost/${attachments[0]?.sha256}.png`);
    expect(imgs[0]).toHaveAttribute("loading", "lazy");

    await user.click(screen.getByRole("button", { name: "查看图 1" }));
    const dialog = await screen.findByRole("dialog");
    expect(within(dialog).getByRole("heading", { name: "图 1" })).toBeInTheDocument();
    const lightboxImg = within(dialog).getByRole("img", { name: "图 1" });
    expect(lightboxImg).toHaveAttribute("src", `http://attachment.localhost/${attachments[0]?.sha256}.png`);
    expect(lightboxImg).toHaveAttribute("loading", "lazy");

    expect(within(dialog).queryByRole("button", { name: "关闭" })).toBeNull();
    await user.click(within(dialog).getByRole("button", { name: "关闭对话框" }));
    expect(screen.queryByRole("dialog")).toBeNull();
  });

  it("非桌面环境、空 sha256、非光栅类型或 404 onError 时展示「图片不可用」紧凑占位，灯箱失败亦可降级并重置", async () => {
    const user = userEvent.setup({ delay: null });
    const valid = makeAttachment(1);

    // 1. 非桌面环境直接显示「图片不可用」
    const nonDesktop = render(
      <AttachmentProvider sessionId="sess-web">
        <MessageAttachments attachments={[valid]} />
      </AttachmentProvider>,
    );
    expect(screen.getByRole("img", { name: "图 1（图片不可用）" })).toHaveTextContent("图片不可用");
    expect(screen.queryByRole("button", { name: "查看图 1" })).toBeNull();
    nonDesktop.unmount();

    // 2. 桌面环境下空 sha256 / SVG 降级，404 图片 onError 切换占位，灯箱 onError 降级并在关闭后恢复
    installDesktopConvertSrc();
    const legacyEmpty = makeAttachment(2, { sha256: "" });
    const svgUnsafe = makeAttachment(3, { mediaType: "image/svg+xml" });
    const flaky = makeAttachment(4);

    render(
      <AttachmentProvider sessionId="sess-fallback">
        <MessageAttachments attachments={[valid, legacyEmpty, svgUnsafe, flaky]} />
        <ToolImageTriggerProbe url={`http://attachment.localhost/${valid.sha256}.png`} title="shot.png" />
      </AttachmentProvider>,
    );

    expect(screen.getByRole("img", { name: "图 2（图片不可用）" })).toHaveTextContent("2");
    expect(screen.getByRole("img", { name: "图 3（图片不可用）" })).toHaveTextContent("图片不可用");

    // 缩略图 404 触发 onError -> 切换为「图片不可用」
    const flakyImg = screen.getByRole("img", { name: "图 4" });
    fireEvent.error(flakyImg);
    const unavailableFour = screen.getByRole("img", { name: "图 4（图片不可用）" });
    expect(unavailableFour).toHaveTextContent("图片不可用");
    await user.click(unavailableFour);
    expect(screen.queryByRole("dialog")).toBeNull();

    // 共用灯箱打开且支持 onError 降级与关闭重置
    await user.click(screen.getByRole("button", { name: "打开工具图：shot.png" }));
    const dialog = await screen.findByRole("dialog");
    expect(within(dialog).getByRole("heading", { name: "shot.png" })).toBeInTheDocument();
    const dialogImg = within(dialog).getByRole("img", { name: "shot.png" });
    fireEvent.error(dialogImg);
    expect(within(dialog).getByText("图片不可用")).toBeInTheDocument();
    expect(within(dialog).queryByRole("img")).toBeNull();

    expect(within(dialog).queryByRole("button", { name: "关闭" })).toBeNull();
    await user.click(within(dialog).getByRole("button", { name: "关闭对话框" }));
    expect(screen.queryByRole("dialog")).toBeNull();

    await user.click(screen.getByRole("button", { name: "查看图 1" }));
    const reopened = await screen.findByRole("dialog");
    expect(within(reopened).getByRole("img", { name: "图 1" })).toBeInTheDocument();
  });

  it("切换 sessionId 时自动关闭已打开的灯箱并重置其 failedUrl 状态", async () => {
    installDesktopConvertSrc();
    const user = userEvent.setup({ delay: null });
    const att = makeAttachment(5);

    const { rerender } = render(
      <AttachmentProvider sessionId="sess-a">
        <MessageAttachments attachments={[att]} />
      </AttachmentProvider>,
    );

    await user.click(screen.getByRole("button", { name: "查看图 1" }));
    const dialog = screen.getByRole("dialog");
    fireEvent.error(within(dialog).getByRole("img", { name: "图 1" }));
    expect(within(dialog).getByText("图片不可用")).toBeInTheDocument();

    rerender(
      <AttachmentProvider sessionId="sess-b">
        <MessageAttachments attachments={[att]} />
      </AttachmentProvider>,
    );
    expect(screen.queryByRole("dialog")).toBeNull();

    // 切回 sess-a 再次打开同一 URL 时，不会残留上一次未点关闭按钮时的失败态
    rerender(
      <AttachmentProvider sessionId="sess-a">
        <MessageAttachments attachments={[att]} />
      </AttachmentProvider>,
    );
    await user.click(screen.getByRole("button", { name: "查看图 1" }));
    expect(within(screen.getByRole("dialog")).getByRole("img", { name: "图 1" })).toBeInTheDocument();
  });
});
