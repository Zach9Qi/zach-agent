import { act, fireEvent, render, screen, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { afterEach, describe, expect, it, vi } from "vitest";

import type { ImageAttachmentInput, SessionAttachmentDto } from "@/types/ipc-chat";

import { AttachmentProvider, MessageAttachments } from "./AttachmentViews";
import { useAttachmentUi } from "./use-composer-attachments";

type TauriInvokeFn = (cmd: string, args?: Record<string, unknown>) => Promise<unknown>;

type TauriConvertWindow = Window & {
  isTauri?: boolean;
  __TAURI_INTERNALS__?: {
    convertFileSrc: (filePath: string, protocol?: string) => string;
    invoke?: TauriInvokeFn;
  };
};

function installDesktopBridge(invokeImpl?: TauriInvokeFn) {
  const invoke = vi.fn<TauriInvokeFn>(
    invokeImpl ??
      (async (cmd) => {
        if (cmd === "save_image") return { saved: true };
        return undefined;
      }),
  );
  const win = window as TauriConvertWindow;
  win.isTauri = true;
  win.__TAURI_INTERNALS__ = {
    convertFileSrc: (filePath: string, protocol = "asset") => `http://${protocol}.localhost/${filePath}`,
    invoke: (cmd, args) => invoke(cmd, args),
  };
  return { invoke };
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

function ToolImageTriggerProbe({
  url,
  title,
  source,
  suggestedName,
}: {
  url: string;
  title: string;
  source?: ImageAttachmentInput;
  suggestedName?: string;
}) {
  const { openLightbox } = useAttachmentUi();
  return (
    <button
      type="button"
      onClick={() =>
        openLightbox({
          url,
          title,
          alt: title,
          ...(source ? { source } : {}),
          ...(suggestedName ? { suggestedName } : {}),
        })
      }
    >
      {`打开工具图：${title}`}
    </button>
  );
}

afterEach(() => {
  vi.useRealTimers();
  vi.restoreAllMocks();
  const win = window as TauriConvertWindow;
  delete win.isTauri;
  delete win.__TAURI_INTERNALS__;
});

describe("AttachmentProvider 与 MessageAttachments（attachment:// 直连）", () => {
  it("直接经 attachmentUrl 懒加载原图，支持多图同屏渲染与极简灯箱交互", async () => {
    installDesktopBridge();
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
    installDesktopBridge();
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
    installDesktopBridge();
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

  it("灯箱顶栏支持复制（1.5s 勾号复位与连击重置计时）与下载（保存成功及取消均不报错）", async () => {
    vi.useFakeTimers();
    let saveCalls = 0;
    const { invoke } = installDesktopBridge(async (cmd) => {
      if (cmd === "save_image") {
        saveCalls += 1;
        return { saved: saveCalls === 1 };
      }
      return undefined;
    });
    const att = makeAttachment(6);

    render(
      <AttachmentProvider sessionId="sess-actions" isDesktop>
        <MessageAttachments attachments={[att]} />
      </AttachmentProvider>,
    );

    fireEvent.click(screen.getByRole("button", { name: "查看图 1" }));
    const dialog = screen.getByRole("dialog");
    const copyBtn = within(dialog).getByRole("button", { name: "复制图片" });
    const saveBtn = within(dialog).getByRole("button", { name: "下载图片" });
    const closeBtn = within(dialog).getByRole("button", { name: "关闭对话框" });

    // 复制与下载按钮均位于关闭按钮左侧。
    expect(copyBtn.compareDocumentPosition(saveBtn) & Node.DOCUMENT_POSITION_FOLLOWING).toBeTruthy();
    expect(saveBtn.compareDocumentPosition(closeBtn) & Node.DOCUMENT_POSITION_FOLLOWING).toBeTruthy();
    expect(copyBtn).toBeEnabled();
    expect(saveBtn).toBeEnabled();

    // 首次复制成功 -> 切换为「已复制图片」，1000ms 后再次点击重置 1500ms 倒计时。
    await act(async () => {
      fireEvent.click(copyBtn);
    });
    expect(invoke).toHaveBeenCalledWith("copy_image", {
      input: { source: { kind: "blob_ref", sha256: att.sha256 } },
    });
    expect(within(dialog).getByRole("button", { name: "已复制图片" })).toBeInTheDocument();

    act(() => {
      vi.advanceTimersByTime(1000);
    });
    expect(within(dialog).getByRole("button", { name: "已复制图片" })).toBeInTheDocument();

    await act(async () => {
      fireEvent.click(within(dialog).getByRole("button", { name: "已复制图片" }));
    });
    act(() => {
      vi.advanceTimersByTime(1000);
    });
    expect(within(dialog).getByRole("button", { name: "已复制图片" })).toBeInTheDocument();
    act(() => {
      vi.advanceTimersByTime(500);
    });
    expect(within(dialog).getByRole("button", { name: "复制图片" })).toBeInTheDocument();

    // 下载保存成功与用户取消（saved: false）均不产生错误提示。
    await act(async () => {
      fireEvent.click(saveBtn);
    });
    expect(invoke).toHaveBeenCalledWith("save_image", {
      input: { source: { kind: "blob_ref", sha256: att.sha256 }, suggestedName: "图 1" },
    });
    expect(within(dialog).queryByRole("alert")).toBeNull();

    await act(async () => {
      fireEvent.click(saveBtn);
    });
    expect(saveCalls).toBe(2);
    expect(within(dialog).queryByRole("alert")).toBeNull();
  });

  it("复制/下载失败展示内联错误且不伪报成功，进行中防重入，卸载安全清理", async () => {
    let resolveCopy: (() => void) | null = null;
    let rejectSave: ((err: unknown) => void) | null = null;
    let copyCount = 0;

    const { invoke } = installDesktopBridge((cmd) => {
      if (cmd === "copy_image") {
        copyCount += 1;
        if (copyCount === 1) {
          return new Promise<void>((resolve) => {
            resolveCopy = resolve;
          });
        }
        return Promise.reject({ code: "INTERNAL", message: "剪贴板写入被拒绝" });
      }
      if (cmd === "save_image") {
        return new Promise<never>((_, reject) => {
          rejectSave = reject;
        });
      }
      return Promise.resolve(undefined);
    });

    const att = makeAttachment(7);
    render(
      <AttachmentProvider sessionId="sess-err" isDesktop>
        <MessageAttachments attachments={[att]} />
      </AttachmentProvider>,
    );

    fireEvent.click(screen.getByRole("button", { name: "查看图 1" }));
    const dialog = screen.getByRole("dialog");
    const copyBtn = within(dialog).getByRole("button", { name: "复制图片" });
    const saveBtn = within(dialog).getByRole("button", { name: "下载图片" });

    // 1. 进行中防重入：连击复制与下载只发送一次 IPC，且两按钮均禁用。
    fireEvent.click(copyBtn);
    fireEvent.click(copyBtn);
    fireEvent.click(saveBtn);
    expect(invoke).toHaveBeenCalledTimes(1);
    expect(copyBtn).toBeDisabled();
    expect(copyBtn).toHaveAttribute("aria-busy", "true");
    expect(saveBtn).toBeDisabled();

    await act(async () => {
      resolveCopy?.();
    });
    expect(within(dialog).getByRole("button", { name: "已复制图片" })).toBeEnabled();

    // 2. 处于已复制勾号态时再次复制失败：立即清除勾号并展示内联错误，不伪报成功。
    await act(async () => {
      fireEvent.click(within(dialog).getByRole("button", { name: "已复制图片" }));
    });
    expect(within(dialog).getByRole("button", { name: "复制图片" })).toBeInTheDocument();
    expect(within(dialog).getByRole("alert")).toHaveTextContent("剪贴板写入被拒绝");

    // 3. 可关闭错误提示，随后下载失败重新就近展示错误；关闭灯箱卸载后挂起承诺落定不抛错。
    fireEvent.click(within(dialog).getByRole("button", { name: "关闭操作错误提示" }));
    expect(within(dialog).queryByRole("alert")).toBeNull();

    fireEvent.click(saveBtn);
    expect(saveBtn).toHaveAttribute("aria-busy", "true");
    await act(async () => {
      rejectSave?.({ code: "INTERNAL", message: "目标磁盘不可写" });
    });
    expect(within(dialog).getByRole("alert")).toHaveTextContent("目标磁盘不可写");

    // 挂起中直接关闭灯箱卸载，resolve 后无异常。
    let resolveAfterClose: (() => void) | null = null;
    invoke.mockImplementationOnce(
      () =>
        new Promise<void>((resolve) => {
          resolveAfterClose = resolve;
        }),
    );
    fireEvent.click(within(dialog).getByRole("button", { name: "复制图片" }));
    fireEvent.click(within(dialog).getByRole("button", { name: "关闭对话框" }));
    expect(screen.queryByRole("dialog")).toBeNull();
    await act(async () => {
      resolveAfterClose?.();
    });
  });

  it("非桌面态、缺少结构化 source 或图片 onError 失败时禁用复制与下载按钮", () => {
    const valid = makeAttachment(8);
    const dataUrl = "data:image/png;base64,iVBORw0KGgo=";
    const inlineSource: ImageAttachmentInput = {
      kind: "inline",
      mediaType: "image/png",
      base64Data: "iVBORw0KGgo=",
    };

    // 1. 非桌面预览态（即使有结构化 source）禁用操作按钮。
    const web = render(
      <AttachmentProvider sessionId="sess-web-disabled" isDesktop={false}>
        <ToolImageTriggerProbe url={dataUrl} title="图 1" source={inlineSource} suggestedName="图 1" />
      </AttachmentProvider>,
    );
    fireEvent.click(screen.getByRole("button", { name: "打开工具图：图 1" }));
    const webDialog = screen.getByRole("dialog");
    expect(within(webDialog).getByRole("button", { name: "复制图片" })).toBeDisabled();
    expect(within(webDialog).getByRole("button", { name: "下载图片" })).toBeDisabled();
    web.unmount();

    // 2. 桌面态缺少 source -> 禁用；有 source 但 onError 加载失败 -> 切换禁用。
    installDesktopBridge();
    render(
      <AttachmentProvider sessionId="sess-desktop-disabled" isDesktop>
        <MessageAttachments attachments={[valid]} />
        <ToolImageTriggerProbe url={dataUrl} title="无源图" />
      </AttachmentProvider>,
    );

    fireEvent.click(screen.getByRole("button", { name: "打开工具图：无源图" }));
    const noSourceDialog = screen.getByRole("dialog");
    expect(within(noSourceDialog).getByRole("button", { name: "复制图片" })).toBeDisabled();
    expect(within(noSourceDialog).getByRole("button", { name: "下载图片" })).toBeDisabled();
    fireEvent.click(within(noSourceDialog).getByRole("button", { name: "关闭对话框" }));

    fireEvent.click(screen.getByRole("button", { name: "查看图 1" }));
    const failedDialog = screen.getByRole("dialog");
    expect(within(failedDialog).getByRole("button", { name: "复制图片" })).toBeEnabled();
    expect(within(failedDialog).getByRole("button", { name: "下载图片" })).toBeEnabled();
    fireEvent.error(within(failedDialog).getByRole("img", { name: "图 1" }));
    expect(within(failedDialog).getByRole("button", { name: "复制图片" })).toBeDisabled();
    expect(within(failedDialog).getByRole("button", { name: "下载图片" })).toBeDisabled();
  });
});
