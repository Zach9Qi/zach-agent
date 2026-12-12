import { fireEvent, render, screen } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { useState } from "react";
import { describe, expect, it, vi } from "vitest";

import type { RightPaneModuleId } from "@/types/ui-navigation";

import {
  RightPane,
  type RightPaneLayoutProps,
  type RightPaneModuleDescriptor,
  type RightPaneViewportRect,
} from "./RightPane";

function StatefulModuleBody({ id }: { id: RightPaneModuleId }) {
  const [value, setValue] = useState("");
  return (
    <input
      aria-label={`模块输入-${id}`}
      value={value}
      onChange={(event) => setValue(event.target.value)}
    />
  );
}

function makeModule(
  id: RightPaneModuleId,
  label: string,
  headerContent?: RightPaneModuleDescriptor["headerContent"],
): RightPaneModuleDescriptor {
  return {
    id,
    label,
    ...(headerContent !== undefined ? { headerContent } : {}),
    renderContent: ({ active }) => (
      <div data-testid={`mod-${id}`} data-active={String(active)}>
        <StatefulModuleBody id={id} />
      </div>
    ),
  };
}

const baseLayout: RightPaneLayoutProps = {
  dock: "right",
  size: 480,
  minSize: 320,
  maxSize: 666,
  onToggleDock: vi.fn(),
  onPreviewSize: vi.fn(),
  onCommitSize: vi.fn(),
  onResetSize: vi.fn(),
};

describe("RightPane 双停靠可扩展面板壳与分隔手柄", () => {
  it("无模块或冷启动尚未展开时不渲染面板与分隔线", () => {
    const { container, rerender } = render(
      <RightPane
        open
        visible
        modules={[]}
        activeModuleId="terminal"
        visitedModuleIds={new Set()}
        layout={baseLayout}
        onSelectModule={vi.fn()}
      />,
    );
    expect(container.firstChild).toBeNull();

    rerender(
      <RightPane
        open={false}
        visible
        modules={[makeModule("terminal", "终端")]}
        activeModuleId="terminal"
        visitedModuleIds={new Set()}
        layout={baseLayout}
        onSelectModule={vi.fn()}
      />,
    );
    expect(container.firstChild).toBeNull();
  });

  it("单模块隐藏模块切换段、不重复渲染收起钮，并提供停靠方位切换", async () => {
    const user = userEvent.setup({ delay: null });
    const onToggleDock = vi.fn();
    const { rerender } = render(
      <RightPane
        open
        visible
        modules={[makeModule("terminal", "终端", <span>终端标签栏</span>)]}
        activeModuleId="terminal"
        visitedModuleIds={new Set(["terminal"])}
        layout={{ ...baseLayout, onToggleDock }}
        onSelectModule={vi.fn()}
      />,
    );

    expect(screen.queryByRole("tablist")).toBeNull();
    expect(screen.queryByRole("button", { name: "收起右侧面板" })).toBeNull();
    expect(screen.getByText("终端标签栏")).toBeVisible();
    await user.click(screen.getByRole("button", { name: "停靠到底部" }));
    expect(onToggleDock).toHaveBeenCalledOnce();

    rerender(
      <RightPane
        open
        visible
        modules={[makeModule("terminal", "终端", <span>终端标签栏</span>)]}
        activeModuleId="terminal"
        visitedModuleIds={new Set(["terminal"])}
        layout={{ ...baseLayout, dock: "bottom", size: 260, minSize: 160, maxSize: 452, onToggleDock }}
        onSelectModule={vi.fn()}
      />,
    );
    expect(screen.getByRole("complementary", { name: "底部工作面板" })).toHaveAttribute(
      "data-right-pane-dock",
      "bottom",
    );
    expect(screen.getByRole("button", { name: "停靠到右侧" })).toBeVisible();
  });

  it("多模块渲染 tablist 支持键盘切换，并以 hidden + inert 保持后台模块挂载状态", async () => {
    const user = userEvent.setup({ delay: null });
    const modules = [makeModule("terminal", "终端"), makeModule("preview", "预览")];

    function Harness() {
      const [active, setActive] = useState<RightPaneModuleId>("terminal");
      const [visited, setVisited] = useState<ReadonlySet<RightPaneModuleId>>(
        () => new Set<RightPaneModuleId>(["terminal"]),
      );
      return (
        <RightPane
          open
          visible
          modules={modules}
          activeModuleId={active}
          visitedModuleIds={visited}
          layout={baseLayout}
          onSelectModule={(next) => {
            setActive(next);
            setVisited((prev) => new Set(prev).add(next));
          }}
        />
      );
    }

    render(<Harness />);
    const termTab = screen.getByRole("tab", { name: "终端" });
    const previewTab = screen.getByRole("tab", { name: "预览" });
    expect(termTab).toHaveAttribute("aria-selected", "true");
    expect(previewTab).toHaveAttribute("aria-selected", "false");

    await user.type(screen.getByLabelText("模块输入-terminal"), "保留的终端草稿");

    termTab.focus();
    await user.keyboard("{ArrowRight}");
    expect(previewTab).toHaveAttribute("aria-selected", "true");
    expect(previewTab).toHaveFocus();
    const terminalPanel = document.querySelector('[data-right-pane-module="terminal"]');
    expect(terminalPanel).toHaveAttribute("hidden");
    expect(terminalPanel).toHaveAttribute("inert");
    expect(screen.getByTestId("mod-terminal")).toHaveAttribute("data-active", "false");
    expect(screen.getByTestId("mod-preview")).toHaveAttribute("data-active", "true");

    await user.keyboard("{ArrowLeft}");
    expect(screen.getByLabelText("模块输入-terminal")).toHaveValue("保留的终端草稿");
    expect(screen.getByTestId("mod-terminal")).toHaveAttribute("data-active", "true");
  });

  it("右侧与底部停靠分隔手柄均支持指针拖拽、取消回退、键盘微调与双击复位", async () => {
    const user = userEvent.setup({ delay: null });
    const onPreviewSize = vi.fn();
    const onCommitSize = vi.fn();
    const onResetSize = vi.fn();

    const { rerender } = render(
      <RightPane
        open
        visible
        modules={[makeModule("terminal", "终端")]}
        activeModuleId="terminal"
        visitedModuleIds={new Set(["terminal"])}
        layout={{
          dock: "right",
          size: 480,
          minSize: 320,
          maxSize: 666,
          onToggleDock: vi.fn(),
          onPreviewSize,
          onCommitSize,
          onResetSize,
        }}
        onSelectModule={vi.fn()}
      />,
    );

    const separator = screen.getByRole("separator", { name: "调整右侧面板宽度" });
    expect(separator).toHaveAttribute("aria-orientation", "vertical");
    expect(separator).toHaveAttribute("aria-valuenow", "480");

    // 零位移单击分隔线（如点击聚焦）不得提交持久化宽度，仅清理预览态。
    fireEvent.pointerDown(separator, { button: 0, clientX: 800, pointerId: 1 });
    fireEvent.pointerUp(window);
    expect(onCommitSize).not.toHaveBeenCalled();
    expect(onPreviewSize).toHaveBeenLastCalledWith(null);

    // 向左拖动 60px 加宽至 540px 并松手提交。
    onPreviewSize.mockClear();
    fireEvent.pointerDown(separator, { button: 0, clientX: 800, pointerId: 2 });
    fireEvent.pointerMove(window, { clientX: 740 });
    expect(onPreviewSize).toHaveBeenLastCalledWith(540);
    fireEvent.pointerUp(window);
    expect(onCommitSize).toHaveBeenLastCalledWith(540);

    // 拖动中途 pointercancel 回退预览为 null。
    onPreviewSize.mockClear();
    onCommitSize.mockClear();
    fireEvent.pointerDown(separator, { button: 0, clientX: 800, pointerId: 3 });
    fireEvent.pointerMove(window, { clientX: 760 });
    fireEvent.pointerCancel(window);
    expect(onPreviewSize).toHaveBeenLastCalledWith(null);
    expect(onCommitSize).not.toHaveBeenCalled();

    // 键盘微调与双击复位。
    separator.focus();
    await user.keyboard("{ArrowLeft}");
    expect(onCommitSize).toHaveBeenLastCalledWith(504);
    await user.keyboard("{Shift>}{ArrowRight}{/Shift}");
    expect(onCommitSize).toHaveBeenLastCalledWith(416);
    await user.keyboard("{Home}");
    expect(onCommitSize).toHaveBeenLastCalledWith(666);
    await user.keyboard("{End}");
    expect(onCommitSize).toHaveBeenLastCalledWith(320);

    await user.dblClick(separator);
    expect(onResetSize).toHaveBeenCalledOnce();

    // 切至底部停靠：horizontal 分隔手柄支持纵向拖拽与上下方向键。
    onPreviewSize.mockClear();
    onCommitSize.mockClear();
    rerender(
      <RightPane
        open
        visible
        modules={[makeModule("terminal", "终端")]}
        activeModuleId="terminal"
        visitedModuleIds={new Set(["terminal"])}
        layout={{
          dock: "bottom",
          size: 260,
          minSize: 160,
          maxSize: 452,
          onToggleDock: vi.fn(),
          onPreviewSize,
          onCommitSize,
          onResetSize,
        }}
        onSelectModule={vi.fn()}
      />,
    );

    const hSep = screen.getByRole("separator", { name: "调整底部面板高度" });
    expect(hSep).toHaveAttribute("aria-orientation", "horizontal");
    fireEvent.pointerDown(hSep, { button: 0, clientY: 500, pointerId: 4 });
    fireEvent.pointerMove(window, { clientY: 440 });
    expect(onPreviewSize).toHaveBeenLastCalledWith(320);
    fireEvent.pointerUp(window);
    expect(onCommitSize).toHaveBeenLastCalledWith(320);

    hSep.focus();
    await user.keyboard("{ArrowUp}");
    expect(onCommitSize).toHaveBeenLastCalledWith(284);
    await user.keyboard("{ArrowDown}");
    expect(onCommitSize).toHaveBeenLastCalledWith(236);
  });

  it("视口 DOMRect 观测在前台报告矩形，切入设置页隐藏或收起工作面板时立即挂起为 null", () => {
    const rects: Array<RightPaneViewportRect | null> = [];
    const { rerender } = render(
      <RightPane
        open
        visible
        modules={[makeModule("terminal", "终端")]}
        activeModuleId="terminal"
        visitedModuleIds={new Set(["terminal"])}
        layout={baseLayout}
        onSelectModule={vi.fn()}
        onViewportRectChange={(rect) => rects.push(rect)}
      />,
    );

    expect(rects.at(-1)).toEqual({ x: 0, y: 0, width: 0, height: 0 });

    rerender(
      <RightPane
        open
        visible={false}
        modules={[makeModule("terminal", "终端")]}
        activeModuleId="terminal"
        visitedModuleIds={new Set(["terminal"])}
        layout={baseLayout}
        onSelectModule={vi.fn()}
        onViewportRectChange={(rect) => rects.push(rect)}
      />,
    );
    rerender(
      <RightPane
        open={false}
        visible
        modules={[makeModule("terminal", "终端")]}
        activeModuleId="terminal"
        visitedModuleIds={new Set(["terminal"])}
        layout={baseLayout}
        onSelectModule={vi.fn()}
        onViewportRectChange={(rect) => rects.push(rect)}
      />,
    );
    expect(rects.at(-1)).toBeNull();
    const collapsedAside = document.querySelector("[data-right-pane]");
    expect(collapsedAside).toHaveAttribute("hidden");
    expect(collapsedAside).toHaveAttribute("inert");
  });
});
