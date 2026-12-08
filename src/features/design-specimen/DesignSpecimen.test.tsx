import { render, screen, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { afterEach, describe, expect, it } from "vitest";

import { DesignSpecimen } from "./DesignSpecimen";

afterEach(() => {
  delete document.documentElement.dataset.theme;
});

describe("DesignSpecimen 主题切换", () => {
  it("深色/浅色写入 html[data-theme]，跟随系统移除该属性", async () => {
    const user = userEvent.setup();
    render(<DesignSpecimen />);
    const bar = screen.getByRole("group", { name: "主题" });

    await user.click(within(bar).getByRole("button", { name: "深色" }));
    expect(document.documentElement.dataset.theme).toBe("dark");
    expect(within(bar).getByRole("button", { name: "深色" })).toHaveAttribute("aria-pressed", "true");

    await user.click(within(bar).getByRole("button", { name: "浅色" }));
    expect(document.documentElement.dataset.theme).toBe("light");

    await user.click(within(bar).getByRole("button", { name: "跟随系统" }));
    expect(document.documentElement).not.toHaveAttribute("data-theme");
    expect(within(bar).getByRole("button", { name: "跟随系统" })).toHaveAttribute("aria-pressed", "true");
  });

  it("选中项悬停时仍保持选中底，不被 plain 变体的悬停底覆盖", async () => {
    const user = userEvent.setup();
    render(<DesignSpecimen />);
    const bar = screen.getByRole("group", { name: "主题" });

    await user.click(within(bar).getByRole("button", { name: "深色" }));

    const selected = within(bar).getByRole("button", { name: "深色" });
    expect(selected).toHaveClass("bg-fill-selected", "hover:bg-fill-selected");
    expect(selected).not.toHaveClass("hover:bg-fill-hover");
    expect(within(bar).getByRole("button", { name: "浅色" })).toHaveClass("hover:bg-fill-hover");
  });
});

describe("DesignSpecimen 步骤时间轴", () => {
  it("点击汇总条原位展开步骤列表，再次点击收折", async () => {
    const user = userEvent.setup();
    render(<DesignSpecimen />);
    const summary = screen.getByRole("button", { name: /已完成 4 步/ });

    // 收折时内容仍在 DOM 里做过渡，必须 inert，否则 Tab 会停在不可见的步骤按钮上。
    const region = document.getElementById(summary.getAttribute("aria-controls") ?? "");
    expect(region).not.toBeNull();

    expect(summary).toHaveAttribute("aria-expanded", "false");
    expect(screen.queryByRole("list", { name: "执行步骤" })).not.toBeInTheDocument();
    expect(region).toHaveAttribute("inert");

    await user.click(summary);
    expect(summary).toHaveAttribute("aria-expanded", "true");
    expect(screen.getByRole("list", { name: "执行步骤" })).toBeInTheDocument();
    expect(region).not.toHaveAttribute("inert");

    await user.click(summary);
    expect(summary).toHaveAttribute("aria-expanded", "false");
    expect(screen.queryByRole("list", { name: "执行步骤" })).not.toBeInTheDocument();
    expect(region).toHaveAttribute("inert");
  });

  it("点击单步展开等宽入参出参块，再次点击收折", async () => {
    const user = userEvent.setup();
    render(<DesignSpecimen />);
    await user.click(screen.getByRole("button", { name: /已完成 4 步/ }));
    const steps = screen.getByRole("list", { name: "执行步骤" });
    const step = within(steps).getByRole("button", { name: /读取 crates\/agent-core\/src\/plugin.rs/ });

    expect(step).toHaveAttribute("aria-expanded", "false");
    expect(screen.queryByRole("region", { name: /读取 crates\/agent-core\/src\/plugin.rs 的入参与出参/ })).toBeNull();

    await user.click(step);
    const io = screen.getByRole("region", { name: /读取 crates\/agent-core\/src\/plugin.rs 的入参与出参/ });
    expect(io).toHaveTextContent("入参");
    expect(io).toHaveTextContent("出参");

    await user.click(step);
    expect(step).toHaveAttribute("aria-expanded", "false");
    expect(document.getElementById(step.getAttribute("aria-controls") ?? "")).toHaveAttribute("inert");
    expect(screen.queryByRole("region", { name: /读取 crates\/agent-core\/src\/plugin.rs 的入参与出参/ })).toBeNull();
  });

  it("运行态汇总显示当前动作与呼吸圆点", () => {
    render(<DesignSpecimen />);

    const running = screen.getByRole("button", { name: /正在读取/ });
    expect(running.querySelector(".animate-breathe")).not.toBeNull();
  });
});

describe("DesignSpecimen 实景元素", () => {
  it("包含普通与高危两张审批卡、带 aria-label 的输入舱与底部固定入口", () => {
    render(<DesignSpecimen />);

    expect(screen.getAllByRole("group", { name: /请求/ })).toHaveLength(2);
    // 页面上最新的一张是高危卡，默认焦点应落在它的“拒绝”上（patterns.md 第 5 节）。高危卡本来就最后挂载，
    // 这条断言约束不到普通卡的 autoFocus={false}；“不抢焦点”由 ApprovalCard.test.tsx 的多卡用例覆盖。
    const latest = screen.getByRole("group", { name: "请求删除工作区外的目录" });
    expect(within(latest).getByRole("button", { name: "拒绝" })).toHaveFocus();
    expect(screen.getByRole("textbox", { name: "输入消息" })).toBeInTheDocument();
    for (const name of ["知识库", "插件", "用量与审计", "设置"]) {
      expect(screen.getByRole("button", { name })).toBeInTheDocument();
    }
  });

  it("输入舱空输入时禁用发送，输入后可发送", async () => {
    const user = userEvent.setup();
    render(<DesignSpecimen />);
    const send = screen.getByRole("button", { name: "发送" });

    expect(send).toBeDisabled();
    await user.type(screen.getByRole("textbox", { name: "输入消息" }), "继续");
    expect(send).toBeEnabled();
  });

  it("工作台实景输入舱采用整宽停靠层与不拦截指针的 composer-fade 遮挡，且遮挡排在阅读列之前", () => {
    render(<DesignSpecimen />);

    const form = screen.getByRole("textbox", { name: "输入消息" }).closest("form");
    const column = form?.parentElement;
    const dock = column?.parentElement;
    expect(dock).not.toBeNull();
    expect(dock).toHaveClass("sticky", "bottom-0", "z-10", "w-full");
    expect(dock?.className).not.toContain("max-w-");

    expect(column).toHaveClass("relative", "mx-auto", "w-full", "max-w-[840px]", "pt-2", "pb-4");

    const veil = dock?.querySelector(".composer-fade");
    expect(veil).not.toBeNull();
    expect(veil).toHaveClass("pointer-events-none", "absolute", "inset-x-0", "-top-8", "bottom-0");
    expect(veil).toHaveAttribute("aria-hidden", "true");
    expect(
      (veil as Element).compareDocumentPosition(column as Node) & Node.DOCUMENT_POSITION_FOLLOWING,
    ).toBe(Node.DOCUMENT_POSITION_FOLLOWING);
  });
});

describe("DesignSpecimen 设置面板演示", () => {
  it("760px 宽幅单列内至少两个命名分组，行内控件含按钮与自定义 select", () => {
    render(<DesignSpecimen />);

    const panel = screen.getByRole("region", { name: "设置面板" });
    expect(panel).toHaveClass("max-w-[760px]", "mx-auto");
    const groups = within(panel).getAllByRole("group");
    expect(groups.length).toBeGreaterThanOrEqual(2);
    expect(within(panel).getAllByRole("combobox").length).toBeGreaterThan(0);
    expect(within(panel).getAllByRole("button").length).toBeGreaterThan(0);
    // 每个 select 都要能通过行标签找到，插件面板复用时同样依赖这一点。
    for (const select of within(panel).getAllByRole("combobox")) {
      expect(select).toHaveAccessibleName();
    }
  });
});
