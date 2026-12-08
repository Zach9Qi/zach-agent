import { render, screen, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { useState } from "react";
import { describe, expect, it, vi } from "vitest";

import { Dialog } from "./dialog";
import { SearchField } from "./search-field";

function ControlledSearch({
  initial = "",
  size = "md",
  surface = "canvas",
  preventEnterSubmit = false,
  onFormSubmit,
}: {
  initial?: string;
  size?: "sm" | "md";
  surface?: "canvas" | "subtle";
  preventEnterSubmit?: boolean;
  onFormSubmit?: () => void;
}) {
  const [value, setValue] = useState(initial);
  return (
    <form
      onSubmit={(event) => {
        event.preventDefault();
        onFormSubmit?.();
      }}
    >
      <SearchField
        value={value}
        onValueChange={setValue}
        aria-label="搜索设置"
        clearLabel="清空搜索词"
        placeholder="搜索设置"
        size={size}
        surface={surface}
        preventEnterSubmit={preventEnterSubmit}
      />
    </form>
  );
}

describe("SearchField 搜索输入原语", () => {
  it("支持输入、点击清空与 Escape 清空，且不同尺寸档位输出统一高度与字号", async () => {
    const user = userEvent.setup();
    render(<ControlledSearch />);

    const box = screen.getByRole("searchbox", { name: "搜索设置" });
    expect(box).toHaveClass("h-8", "text-ui", "bg-surface-canvas");
    expect(screen.queryByRole("button", { name: "清空搜索词" })).toBeNull();

    await user.type(box, "模型");
    expect(box).toHaveValue("模型");
    const clearBtn = screen.getByRole("button", { name: "清空搜索词" });
    await user.click(clearBtn);
    expect(box).toHaveValue("");
    expect(box).toHaveFocus();
    expect(screen.queryByRole("button", { name: "清空搜索词" })).toBeNull();

    await user.type(box, "权限");
    await user.keyboard("{Escape}");
    expect(box).toHaveValue("");
  });

  it("紧凑档位与防表单回车提交正常工作", async () => {
    const user = userEvent.setup();
    const onSubmit = vi.fn();
    render(
      <ControlledSearch
        size="sm"
        surface="subtle"
        preventEnterSubmit
        onFormSubmit={onSubmit}
      />,
    );

    const box = screen.getByRole("searchbox", { name: "搜索设置" });
    expect(box).toHaveClass("h-7", "text-meta", "bg-surface-subtle");

    await user.type(box, "claude{Enter}");
    expect(onSubmit).not.toHaveBeenCalled();
  });

  it("嵌在 Dialog 内时按 Escape 先清空搜索词而不关闭外层对话框，空态再按 Escape 才关闭", async () => {
    const user = userEvent.setup();

    function DialogWithSearch() {
      const [open, setOpen] = useState(true);
      const [query, setQuery] = useState("");
      return (
        <Dialog open={open} title="编辑服务商" onClose={() => setOpen(false)}>
          <SearchField
            value={query}
            onValueChange={setQuery}
            aria-label="筛选可用模型"
            clearLabel="清空模型筛选"
            placeholder="搜索模型…"
            size="sm"
          />
        </Dialog>
      );
    }

    render(<DialogWithSearch />);
    const dialog = screen.getByRole("dialog", { name: "编辑服务商" });
    const box = within(dialog).getByRole("searchbox", { name: "筛选可用模型" });

    await user.type(box, "opus");
    expect(box).toHaveValue("opus");

    await user.keyboard("{Escape}");
    expect(box).toHaveValue("");
    expect(screen.getByRole("dialog", { name: "编辑服务商" })).toBeInTheDocument();

    await user.keyboard("{Escape}");
    expect(screen.queryByRole("dialog", { name: "编辑服务商" })).toBeNull();
  });
});
