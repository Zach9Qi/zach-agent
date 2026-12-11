import { fireEvent, render, screen } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { useState } from "react";
import { describe, expect, it, vi } from "vitest";

import type { RightPaneModuleId } from "@/types/ui-navigation";

import {
  RightPane,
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

const baseLayout = {
  width: 460,
  minWidth: 320,
  maxWidth: 611,
  onPreviewWidth: vi.fn(),
  onCommitWidth: vi.fn(),
  onResetWidth: vi.fn(),
};

describe("RightPane 可扩展面板壳与分隔手柄", () => {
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
        onClose={vi.fn()}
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
        onClose={vi.fn()}
      />,
    );
    expect(container.firstChild).toBeNull();
  });

  it("单模块隐藏模块切换段、直接承载模块头内容，收起时调用 onClose", async () => {
    const user = userEvent.setup();
    const onClose = vi.fn();
    render(
      <RightPane
        open
        visible
        modules={[makeModule("terminal", "终端", <span>终端标签栏</span>)]}
        activeModuleId="terminal"
        visitedModuleIds={new Set(["terminal"])}
        layout={baseLayout}
        onSelectModule={vi.fn()}
        onClose={onClose}
      />,
    );

    expect(screen.queryByRole("tablist")).toBeNull();
    expect(screen.getByText("终端标签栏")).toBeVisible();
    await user.click(screen.getByRole("button", { name: "收起右侧面板" }));
    expect(onClose).toHaveBeenCalledOnce();
  });

  it("多模块渲染 tablist 支持键盘切换，并以 hidden + inert 保持后台模块挂载状态", async () => {
    const user = userEvent.setup();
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
          onClose={vi.fn()}
        />
      );
    }

    render(<Harness />);
    const termTab = screen.getByRole("tab", { name: "终端" });
    const previewTab = screen.getByRole("tab", { name: "预览" });
    expect(termTab).toHaveAttribute("aria-selected", "true");
    expect(previewTab).toHaveAttribute("aria-selected", "false");

    await user.type(screen.getByLabelText("模块输入-terminal"), "保留的终端草稿");

    // 键盘右箭头切换至预览模块，终端模块退入后台保持挂载且具备 hidden + inert。
    termTab.focus();
    await user.keyboard("{ArrowRight}");
    expect(previewTab).toHaveAttribute("aria-selected", "true");
    expect(previewTab).toHaveFocus();
    const terminalPanel = document.querySelector('[data-right-pane-module="terminal"]');
    expect(terminalPanel).toHaveAttribute("hidden");
    expect(terminalPanel).toHaveAttribute("inert");
    expect(screen.getByTestId("mod-terminal")).toHaveAttribute("data-active", "false");
    expect(screen.getByTestId("mod-preview")).toHaveAttribute("data-active", "true");

    // 切回终端，输入值完好无损。
    await user.keyboard("{ArrowLeft}");
    expect(screen.getByLabelText("模块输入-terminal")).toHaveValue("保留的终端草稿");
    expect(screen.getByTestId("mod-terminal")).toHaveAttribute("data-active", "true");
  });

  it("分隔手柄支持指针拖拽、取消回退、键盘微调与双击复位", async () => {
    const user = userEvent.setup();
    const onPreviewWidth = vi.fn();
    const onCommitWidth = vi.fn();
    const onResetWidth = vi.fn();

    render(
      <RightPane
        open
        visible
        modules={[makeModule("terminal", "终端")]}
        activeModuleId="terminal"
        visitedModuleIds={new Set(["terminal"])}
        layout={{
          width: 460,
          minWidth: 320,
          maxWidth: 611,
          onPreviewWidth,
          onCommitWidth,
          onResetWidth,
        }}
        onSelectModule={vi.fn()}
        onClose={vi.fn()}
      />,
    );

    const separator = screen.getByRole("separator", { name: "调整右侧面板宽度" });
    expect(separator).toHaveAttribute("aria-orientation", "vertical");
    expect(separator).toHaveAttribute("aria-valuenow", "460");

    // 零位移单击分隔线（如点击聚焦）不得提交持久化宽度，仅清理预览态。
    fireEvent.pointerDown(separator, { button: 0, clientX: 800, pointerId: 1 });
    fireEvent.pointerUp(window);
    expect(onCommitWidth).not.toHaveBeenCalled();
    expect(onPreviewWidth).toHaveBeenLastCalledWith(null);

    // 向左拖动 60px 加宽至 520px 并松手提交。
    onPreviewWidth.mockClear();
    fireEvent.pointerDown(separator, { button: 0, clientX: 800, pointerId: 2 });
    fireEvent.pointerMove(window, { clientX: 740 });
    expect(onPreviewWidth).toHaveBeenLastCalledWith(520);
    fireEvent.pointerUp(window);
    expect(onCommitWidth).toHaveBeenLastCalledWith(520);

    // 拖动中途 pointercancel 回退预览为 null（不以当前钳位宽覆写已保存偏好宽）。
    onPreviewWidth.mockClear();
    onCommitWidth.mockClear();
    fireEvent.pointerDown(separator, { button: 0, clientX: 800, pointerId: 3 });
    fireEvent.pointerMove(window, { clientX: 760 });
    fireEvent.pointerCancel(window);
    expect(onPreviewWidth).toHaveBeenLastCalledWith(null);
    expect(onCommitWidth).not.toHaveBeenCalled();

    // 键盘微调（普通 24px、Shift 64px、Home 最大、End 最小）与双击复位。
    separator.focus();
    await user.keyboard("{ArrowLeft}");
    expect(onCommitWidth).toHaveBeenLastCalledWith(484);
    await user.keyboard("{Shift>}{ArrowRight}{/Shift}");
    expect(onCommitWidth).toHaveBeenLastCalledWith(396);
    await user.keyboard("{Home}");
    expect(onCommitWidth).toHaveBeenLastCalledWith(611);
    await user.keyboard("{End}");
    expect(onCommitWidth).toHaveBeenLastCalledWith(320);

    await user.dblClick(separator);
    expect(onResetWidth).toHaveBeenCalledOnce();
  });

  it("视口 DOMRect 观测在前台报告矩形，切入设置页隐藏或收起右栏时立即挂起为 null", () => {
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
        onClose={vi.fn()}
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
        onClose={vi.fn()}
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
        onClose={vi.fn()}
        onViewportRectChange={(rect) => rects.push(rect)}
      />,
    );
    expect(rects.at(-1)).toBeNull();
    const collapsedAside = document.querySelector("[data-right-pane]");
    expect(collapsedAside).toHaveAttribute("hidden");
    expect(collapsedAside).toHaveAttribute("inert");
  });
});
