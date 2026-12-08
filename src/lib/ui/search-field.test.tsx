import { render, screen } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { useState } from "react";
import { describe, expect, it, vi } from "vitest";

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
});
