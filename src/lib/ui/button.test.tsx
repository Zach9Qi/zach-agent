import { render, screen } from "@testing-library/react";
import { describe, expect, it } from "vitest";

import { Button } from "./button";

describe("Button", () => {
  it("默认是 type=button，放进表单里点击不会意外提交", () => {
    render(
      <form>
        <Button>最小化</Button>
      </form>,
    );

    expect(screen.getByRole("button", { name: "最小化" })).toHaveAttribute("type", "button");
  });

  it("调用方显式传入 type=submit 时保留调用方的值", () => {
    render(<Button type="submit">提交</Button>);

    expect(screen.getByRole("button", { name: "提交" })).toHaveAttribute("type", "submit");
  });

  it("asChild 时不给子元素强加 type 属性", () => {
    render(
      <Button asChild>
        <a href="#docs">文档</a>
      </Button>,
    );

    expect(screen.getByRole("link", { name: "文档" })).not.toHaveAttribute("type");
  });
});

describe("Button 变体", () => {
  it("ink 是唯一的实心墨色主动作，前景用 on-ink", () => {
    render(<Button variant="ink">仅本次允许</Button>);

    const button = screen.getByRole("button", { name: "仅本次允许" });
    expect(button).toHaveClass("bg-ink", "text-on-ink", "hover:bg-ink-hover");
    expect(button).not.toHaveClass("bg-transparent");
  });

  it("outline 用 border-strong 描边、主文字色与 surface-raised 实底，避免在浅灰分组内显成禁用态", () => {
    render(<Button variant="outline">拒绝</Button>);

    const button = screen.getByRole("button", { name: "拒绝" });
    expect(button).toHaveClass("border", "border-border-strong", "text-fg", "bg-surface-raised");
  });

  it("size 档位输出统一高度与圆角，图标按钮统一 rounded-xs", () => {
    render(
      <>
        <Button size="sm">同步</Button>
        <Button size="md">保存</Button>
        <Button size="icon-md" aria-label="关闭">
          ×
        </Button>
      </>,
    );

    expect(screen.getByRole("button", { name: "同步" })).toHaveClass("h-7", "text-meta", "rounded-sm");
    expect(screen.getByRole("button", { name: "保存" })).toHaveClass("h-8", "text-ui", "rounded-sm");
    expect(screen.getByRole("button", { name: "关闭" })).toHaveClass("size-7", "rounded-xs");
  });

  it("plain 与 danger 保持原有的透明底与次级文字色", () => {
    render(
      <>
        <Button>始终允许</Button>
        <Button variant="danger">关闭</Button>
      </>,
    );

    expect(screen.getByRole("button", { name: "始终允许" })).toHaveClass("bg-transparent", "text-fg-secondary");
    expect(screen.getByRole("button", { name: "关闭" })).toHaveClass("hover:bg-danger", "hover:text-on-danger");
  });

  it("destructive 是实心危险确认变体，使用 danger 底色与 on-danger 前景色", () => {
    render(<Button variant="destructive">确认删除</Button>);

    const button = screen.getByRole("button", { name: "确认删除" });
    expect(button).toHaveClass("bg-danger", "text-on-danger", "hover:opacity-90");
    expect(button).not.toHaveClass("bg-transparent");
  });
});
