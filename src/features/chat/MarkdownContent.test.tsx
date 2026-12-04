import { act, fireEvent, render, screen, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

import type * as OpenerModule from "@/services/opener";

import { MarkdownContent } from "./MarkdownContent";

const openExternalUrl = vi.fn();

vi.mock("@/services/opener", async (importOriginal) => {
  const actual = await importOriginal<typeof OpenerModule>();
  return {
    ...actual,
    openExternalUrl: (url: string) => openExternalUrl(url),
  };
});

beforeEach(() => {
  openExternalUrl.mockReset();
  openExternalUrl.mockResolvedValue({ ok: true });
});

afterEach(() => {
  vi.useRealTimers();
});

function collectClassNames(root: HTMLElement): string[] {
  const names = new Set<string>();
  for (const el of root.querySelectorAll<HTMLElement>("[class]")) {
    for (const name of el.getAttribute("class")?.split(/\s+/) ?? []) {
      if (name) names.add(name);
    }
  }
  return [...names];
}

describe("MarkdownContent 渲染", () => {
  it("基础块级与行内语法渲染为对应语义元素", () => {
    const { container } = render(
      <MarkdownContent
        content={[
          "# 一级标题",
          "",
          "#### 四级标题",
          "",
          "- 无序一",
          "- 无序二",
          "",
          "1. 有序一",
          "2. 有序二",
          "",
          "> 引用内容",
          "",
          "行内 `code` 与 ~~删除~~ 文字",
          "",
          "---",
          "",
          "末段",
        ].join("\n")}
      />,
    );

    const h1 = container.querySelector("h1");
    expect(h1).toHaveTextContent("一级标题");
    expect(h1).toHaveClass("text-heading");
    expect(h1).not.toHaveClass("text-title");
    const h4 = container.querySelector("h4");
    expect(h4).toHaveTextContent("四级标题");
    expect(h4).toHaveClass("text-body", "font-medium");
    expect(container.querySelectorAll("ul > li")).toHaveLength(2);
    expect(container.querySelectorAll("ol > li")).toHaveLength(2);
    const quote = container.querySelector("blockquote");
    expect(quote).toHaveTextContent("引用内容");
    expect(quote).toHaveClass("border-l", "border-hairline", "text-fg-secondary");
    const code = container.querySelector("p code");
    expect(code).toHaveTextContent("code");
    expect(code).toHaveClass("font-mono", "text-code", "bg-surface-subtle");
    expect(container.querySelector("del")).toHaveTextContent("删除");
    expect(container.querySelector("hr")).toHaveClass("border-hairline");
    expect(screen.getByText("末段").tagName).toBe("P");
    expect(screen.getByText("末段")).toHaveClass("text-body");
  });

  it("类名只来自语义 Token 与布局工具类，不出现调色板色名、任意值括号与阴影", () => {
    const { container } = render(
      <MarkdownContent
        content={[
          "# 标题",
          "",
          "| a | b |",
          "|:--|--:|",
          "| 1 | 2 |",
          "",
          "- [ ] 待办",
          "- [x] 已办",
          "",
          "```rust",
          "fn main() {}",
          "```",
          "",
          "> 引用 [链接](https://example.com)",
        ].join("\n")}
      />,
    );
    for (const name of collectClassNames(container)) {
      expect(name, name).not.toMatch(/\[|shadow|gradient|-(blue|gray|zinc|slate|red|green|white|black)\b/);
    }
  });

  it("GFM 表格包在横向滚动容器内，单元格发丝线分隔、无外框与阴影，对齐行生效", () => {
    const { container } = render(
      <MarkdownContent content={["| 左 | 中 | 右 |", "|:--|:-:|--:|", "| a | b | c |"].join("\n")} />,
    );
    const table = container.querySelector("table");
    expect(table).not.toBeNull();
    const scroller = table?.parentElement;
    expect(scroller).toHaveClass("overflow-x-auto");
    expect(scroller?.className).not.toMatch(/border|shadow|rounded/);
    expect(table?.className ?? "").not.toMatch(/shadow|rounded/);
    const headers = container.querySelectorAll("th");
    expect(headers).toHaveLength(3);
    expect(headers[0]).toHaveClass("border-hairline", "font-medium", "text-fg", "text-left");
    expect(headers[1]).toHaveClass("text-center");
    expect(headers[2]).toHaveClass("text-right");
    const cells = container.querySelectorAll("td");
    expect(cells[0]).toHaveClass("border-hairline");
    expect(cells[2]).toHaveClass("text-right");
  });

  it("任务列表渲染只读状态图标，aria-checked 与勾选一致，不渲染原生 checkbox", async () => {
    const { container } = render(<MarkdownContent content={["- [ ] 未完成项", "- [x] 已完成项"].join("\n")} />);
    expect(container.querySelector("input")).toBeNull();
    const boxes = screen.getAllByRole("checkbox");
    expect(boxes).toHaveLength(2);
    expect(boxes[0]).toHaveAttribute("aria-checked", "false");
    expect(boxes[0]).toHaveAttribute("aria-readonly", "true");
    expect(boxes[0]).toHaveAccessibleName("未完成");
    expect(boxes[1]).toHaveAttribute("aria-checked", "true");
    expect(boxes[1]).toHaveAccessibleName("已完成");
    expect(boxes[0]?.querySelector("svg.lucide-square")).not.toBeNull();
    expect(boxes[1]?.querySelector("svg.lucide-square-check")).not.toBeNull();
    for (const box of boxes) {
      expect(box.tagName).not.toBe("BUTTON");
      expect(box).not.toHaveAttribute("tabindex");
    }

    await userEvent.click(boxes[0] as HTMLElement);
    expect(boxes[0]).toHaveAttribute("aria-checked", "false");
    expect(boxes[0]?.closest("li")).toHaveTextContent("未完成项");
  });

  it("围栏代码块渲染为 pre>code，左上角显示语言名，横向滚动不换行", () => {
    const { container } = render(
      <MarkdownContent content={["```rust", "fn main() {", '    println!("hi");', "}", "```"].join("\n")} />,
    );
    const pre = container.querySelector("pre");
    expect(pre).not.toBeNull();
    expect(pre?.querySelector("code")).toHaveTextContent('fn main() { println!("hi"); }', {
      normalizeWhitespace: true,
    });
    expect(pre).toHaveClass("overflow-x-auto", "whitespace-pre", "font-mono", "text-code");
    const block = pre?.parentElement;
    expect(block).toHaveClass("bg-surface-subtle", "border", "border-hairline", "rounded-md");
    expect(block?.className).not.toMatch(/shadow/);
    const language = within(block as HTMLElement).getByText("rust");
    expect(language).toHaveClass("text-meta", "text-fg-secondary");
    expect(within(block as HTMLElement).getByRole("button", { name: "复制代码" })).toBeInTheDocument();
  });

  it("点击复制：writeText 只调用一次且参数为代码原文，图标切到 Check，约 1.5 秒后恢复", async () => {
    vi.useFakeTimers({ shouldAdvanceTime: true });
    const writeText = vi.fn().mockResolvedValue(undefined);
    Object.defineProperty(navigator, "clipboard", { configurable: true, value: { writeText } });
    const source = ["fn main() {", '    println!("hi");', "", "}"].join("\n");
    render(<MarkdownContent content={["```rust", source, "```", "", "后文"].join("\n")} />);

    const button = screen.getByRole("button", { name: "复制代码" });
    expect(button.querySelector("svg.lucide-copy")).not.toBeNull();
    await act(async () => {
      fireEvent.click(button);
    });

    expect(writeText).toHaveBeenCalledTimes(1);
    expect(writeText).toHaveBeenCalledWith(source);
    const copied = screen.getByRole("button", { name: "已复制" });
    expect(copied.querySelector("svg.lucide-check")).not.toBeNull();

    await act(async () => {
      vi.advanceTimersByTime(1400);
    });
    expect(screen.getByRole("button", { name: "已复制" })).toBeInTheDocument();
    await act(async () => {
      vi.advanceTimersByTime(200);
    });
    expect(screen.getByRole("button", { name: "复制代码" })).toBeInTheDocument();
  });

  it("剪贴板写入失败时保持原按钮状态，不抛出未处理 rejection", async () => {
    const writeText = vi.fn().mockRejectedValue(new Error("clipboard denied"));
    Object.defineProperty(navigator, "clipboard", { configurable: true, value: { writeText } });
    render(<MarkdownContent content={"```\nplain text\n```"} />);

    await act(async () => {
      fireEvent.click(screen.getByRole("button", { name: "复制代码" }));
    });
    expect(writeText).toHaveBeenCalledWith("plain text");
    expect(screen.getByRole("button", { name: "复制代码" })).toBeInTheDocument();
    expect(screen.queryByRole("button", { name: "已复制" })).toBeNull();
  });

  it("原始 HTML 不生成 script/img/iframe 元素，也没有任何 on* 属性", () => {
    const { container } = render(
      <MarkdownContent
        content={[
          "<script>alert(1)</script>",
          "",
          '前文 <img src=x onerror="alert(2)"> 中间 <iframe src="https://evil.example"></iframe>',
          "",
          '<div onclick="alert(3)">块级 HTML</div>',
          "",
          '<a href="javascript:alert(4)" onmouseover="alert(5)">伪链接</a>',
        ].join("\n")}
      />,
    );
    expect(container.querySelector("script, img, iframe, div[onclick]")).toBeNull();
    for (const el of container.querySelectorAll("*")) {
      for (const attr of el.getAttributeNames()) {
        expect(attr, `${el.tagName} ${attr}`).not.toMatch(/^on/i);
      }
    }
    for (const anchor of container.querySelectorAll("a")) {
      expect(anchor.getAttribute("href") ?? "").toMatch(/^https?:/);
    }
  });

  it("Markdown 图片不渲染 img，降级为文字“[图片] alt”的外链", async () => {
    const { container } = render(<MarkdownContent content="![架构图](https://example.com/a.png)" />);
    expect(container.querySelector("img")).toBeNull();
    const link = screen.getByRole("link", { name: "[图片] 架构图" });
    expect(link).toHaveAttribute("href", "https://example.com/a.png");
    await userEvent.click(link);
    expect(openExternalUrl).toHaveBeenCalledTimes(1);
    expect(openExternalUrl).toHaveBeenCalledWith("https://example.com/a.png");
  });

  it("非 http(s) 图片地址降级为纯文本，不生成 a", () => {
    const { container } = render(<MarkdownContent content="![本地](file:///etc/a.png)" />);
    expect(container.querySelector("img, a")).toBeNull();
    expect(container).toHaveTextContent("[图片] 本地");
  });

  it("链接内的图片只渲染文字，不嵌套 a", () => {
    const { container } = render(
      <MarkdownContent content="[![徽章](https://example.com/b.svg)](https://example.com/repo)" />,
    );
    expect(container.querySelectorAll("a")).toHaveLength(1);
    expect(container.querySelector("a a")).toBeNull();
    expect(screen.getByRole("link")).toHaveAttribute("href", "https://example.com/repo");
    expect(screen.getByRole("link")).toHaveTextContent("[图片] 徽章");
  });
});

describe("MarkdownContent 流式稳定性", () => {
  it("未闭合代码围栏渲染为代码块，闭合后围栏外文本恢复正文", () => {
    const { container, rerender } = render(<MarkdownContent content={"前文\n\n```ts\nconst a"} />);
    expect(container.querySelector("pre code")).toHaveTextContent("const a");
    expect(within(container.querySelector("pre")?.parentElement as HTMLElement).getByText("ts")).toBeInTheDocument();

    rerender(<MarkdownContent content={"前文\n\n```ts\nconst a = 1;\n```\n\n之后的正文"} />);
    expect(container.querySelector("pre code")).toHaveTextContent("const a = 1;");
    const after = screen.getByText("之后的正文");
    expect(after.tagName).toBe("P");
    expect(after.closest("pre")).toBeNull();
  });

  it("表格只到表头行时按段落渲染，对齐行到达后切换为表格", () => {
    const { container, rerender } = render(<MarkdownContent content={"| 名称 | 值 |"} />);
    expect(container.querySelector("table")).toBeNull();
    expect(container.querySelector("p")).toHaveTextContent("| 名称 | 值 |");

    rerender(<MarkdownContent content={"| 名称 | 值 |\n| --- | --- |"} />);
    expect(container.querySelector("table")).not.toBeNull();
    expect(container.querySelectorAll("th")).toHaveLength(2);

    rerender(<MarkdownContent content={"| 名称 | 值 |\n| --- | --- |\n| a | 1 |"} />);
    expect(container.querySelectorAll("td")).toHaveLength(2);
  });

  it("同一条消息依次追加 200 个增量，每次重渲染不抛异常，最终 DOM 与一次性渲染相同", () => {
    const full = [
      "# 方案对比",
      "",
      "下面给出 **三种** 做法，并附 `代码` 与[文档](https://example.com/doc)。",
      "",
      "| 方案 | 体积 | 说明 |",
      "|:--|--:|:-:|",
      "| A | 30 KB | 轻量 |",
      "| B | 2 MB | 完整 |",
      "",
      "- [ ] 待评估",
      "- [x] 已确认",
      "",
      "> 注意：流式输出会多次重渲染。",
      "",
      "```rust",
      "fn main() {",
      '    println!("hello");',
      "}",
      "```",
      "",
      "1. 第一步",
      "2. 第二步 ~~废弃~~",
      "",
      "---",
      "",
      "![示意](https://example.com/a.png) 结束。",
    ].join("\n");
    const total = 200;
    expect(full.length).toBeGreaterThanOrEqual(total);
    const chunks: string[] = [];
    for (let i = 0; i < total; i += 1) {
      chunks.push(full.slice(Math.floor((i * full.length) / total), Math.floor(((i + 1) * full.length) / total)));
    }
    expect(chunks).toHaveLength(total);
    expect(chunks.every((chunk) => chunk.length > 0)).toBe(true);

    const { container, rerender } = render(<MarkdownContent content="" />);
    let acc = "";
    for (const chunk of chunks) {
      acc += chunk;
      expect(() => rerender(<MarkdownContent content={acc} />)).not.toThrow();
    }
    expect(acc).toBe(full);

    const { container: once } = render(<MarkdownContent content={full} />);
    expect(container.innerHTML).toBe(once.innerHTML);
  });
});

describe("MarkdownContent 链接", () => {
  it("点击 https 链接：preventDefault，只调用一次 openExternalUrl，location 不变", () => {
    const before = window.location.href;
    render(<MarkdownContent content="[文档](https://example.com/x)" />);
    const link = screen.getByRole("link", { name: "文档" });
    expect(link).toHaveAttribute("href", "https://example.com/x");
    expect(link).toHaveClass("text-accent", "hover:underline", "focus-visible:ring-2", "focus-visible:ring-accent");

    const notCancelled = fireEvent.click(link);
    expect(notCancelled).toBe(false);
    expect(openExternalUrl).toHaveBeenCalledTimes(1);
    expect(openExternalUrl).toHaveBeenCalledWith("https://example.com/x");
    expect(window.location.href).toBe(before);
  });

  it("中键点击（auxclick, button=1）同样 preventDefault 并只调用一次；右键（button=2）不触发打开", () => {
    render(<MarkdownContent content="[文档](https://example.com/x)" />);
    const link = screen.getByRole("link", { name: "文档" });
    const rightNotCancelled = fireEvent(link, new MouseEvent("auxclick", { bubbles: true, cancelable: true, button: 2 }));
    expect(rightNotCancelled).toBe(true);
    expect(openExternalUrl).not.toHaveBeenCalled();

    const notCancelled = fireEvent(link, new MouseEvent("auxclick", { bubbles: true, cancelable: true, button: 1 }));
    expect(notCancelled).toBe(false);
    expect(openExternalUrl).toHaveBeenCalledTimes(1);
    expect(openExternalUrl).toHaveBeenCalledWith("https://example.com/x");
  });

  it("非 http(s) 协议、相对路径与锚点渲染为普通文本，不生成 a", () => {
    const samples = [
      "[脚本](javascript:alert(1))",
      "[文件](file:///etc/passwd)",
      "[数据](data:text/html,hi)",
      "[相对](./docs/a.md)",
      "[锚点](#section)",
      "[应用](tauri://localhost/x)",
      "[邮件](mailto:a@example.com)",
      "<mailto:b@example.com>",
    ];
    const { container } = render(<MarkdownContent content={samples.join("\n\n")} />);
    expect(container.querySelector("a")).toBeNull();
    for (const text of ["脚本", "文件", "数据", "相对", "锚点", "应用", "邮件"]) {
      expect(screen.getByText(text)).toBeInTheDocument();
    }
  });

  it("openExternalUrl 返回失败时显示“无法打开链接”提示", async () => {
    openExternalUrl.mockResolvedValue({ ok: false, message: "无法打开链接" });
    render(<MarkdownContent content="[文档](https://example.com/x)" />);
    await userEvent.click(screen.getByRole("link", { name: "文档" }));
    expect(await screen.findByRole("alert")).toHaveTextContent("无法打开链接");
  });
});
