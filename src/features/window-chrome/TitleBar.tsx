import { Button } from "@/lib/ui/button";
import { closeWindow, minimizeWindow, toggleMaximizeWindow } from "@/services/window";

// 窗口控制失败（例如权限被收紧）不应让界面崩溃，只是按钮无效。
function ignoreFailure(action: () => Promise<void>) {
  return () => {
    action().catch(() => undefined);
  };
}

export function TitleBar() {
  return (
    <header
      data-tauri-drag-region
      className="flex h-10 shrink-0 items-center justify-between pl-4 select-none"
    >
      <span data-tauri-drag-region className="text-meta font-medium text-fg-secondary">
        zach-agent
      </span>
      <div className="flex h-full">
        <Button aria-label="最小化" className="h-full w-11 rounded-none" onClick={ignoreFailure(minimizeWindow)}>
          <span aria-hidden>&#x2013;</span>
        </Button>
        <Button aria-label="最大化" className="h-full w-11 rounded-none" onClick={ignoreFailure(toggleMaximizeWindow)}>
          <span aria-hidden>&#x25A1;</span>
        </Button>
        <Button
          aria-label="关闭"
          variant="danger"
          className="h-full w-11 rounded-none"
          onClick={ignoreFailure(closeWindow)}
        >
          <span aria-hidden>&#x2715;</span>
        </Button>
      </div>
    </header>
  );
}
