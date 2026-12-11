import { expect, test } from "@playwright/test";

import { expectNoRuntimeErrors, resolveCssTokenColor, sendChatMessage, trackPageErrors } from "./helpers";
import { DUAL_SCHEMES, saveAcceptanceScreenshot } from "./screenshot";
import { installTauriMock, readInvokedCalls } from "./tauri-mock";

// T-031 A5/A7：经 tauri-mock 流式下发 Markdown 助手消息，核对元素、复制反馈与外链打开路径，亮/暗各留一张截图。
const MARKDOWN_REPLY = [
  "## 迁移方案对比",
  "",
  "下面对比两种做法，详见[迁移文档](https://example.com/migrate)。",
  "",
  "| 方案 | 体积 | 首次加载 |",
  "|:--|--:|:-:|",
  "| highlight.js | 30 KB | 同步 |",
  "| shiki | 2 MB | 异步 |",
  "",
  "- [x] 确认依赖白名单",
  "- [ ] 补充桌面端冒烟",
  "",
  "> 注意：流式输出会多次重渲染，未闭合的围栏先按代码块显示。",
  "",
  "```rust",
  "fn is_app_navigation(url: &Url) -> bool {",
  '    url.scheme() == "tauri"',
  "}",
  "```",
  "",
  "完成后执行 `cargo test -p zach-agent`。",
].join("\n");

const CODE_SOURCE = ["fn is_app_navigation(url: &Url) -> bool {", '    url.scheme() == "tauri"', "}"].join(
  "\n",
);

// 按固定长度切片，模拟 text_delta 增量。
function toChunks(text: string, size: number): Array<{ delayMs: number; delta: string }> {
  const chunks: Array<{ delayMs: number; delta: string }> = [];
  for (let offset = 0; offset < text.length; offset += size) {
    chunks.push({ delayMs: 5, delta: text.slice(offset, offset + size) });
  }
  return chunks;
}

for (const scheme of DUAL_SCHEMES) {
  test.describe(`助手消息 Markdown 渲染（${scheme}）`, () => {
    test.use({ colorScheme: scheme });

    test("标题、表格、任务列表、代码块与链接：复制反馈与外链只走 opener 插件", async ({ page, context }, testInfo) => {
      const errors = trackPageErrors(page);
      await context.grantPermissions(["clipboard-read", "clipboard-write"]);
      await installTauriMock(page, {
        platform: "windows",
        apiKeyConfigured: true,
        sendPlans: [
          {
            kind: "stream",
            sessionId: "sess-md",
            runId: "run-md",
            chunks: toChunks(MARKDOWN_REPLY, 24),
          },
        ],
      });
      await page.goto("/");

      await sendChatMessage(page, "对比两种代码高亮方案", { viaButton: true });

      const assistant = page.locator('[data-message-role="assistant"]');
      await expect(assistant.getByText("cargo test -p zach-agent")).toBeVisible();
      await expect(page.getByRole("button", { name: "发送" })).toBeVisible();

      await expect(assistant.getByRole("heading", { level: 2, name: "迁移方案对比" })).toBeVisible();
      const table = assistant.locator("table");
      await expect(table).toBeVisible();
      await expect(table.locator("th")).toHaveCount(3);
      await expect(table.locator("tbody tr")).toHaveCount(2);
      const tableChrome = await table.evaluate((el) => {
        const scroller = el.parentElement as HTMLElement;
        const style = window.getComputedStyle(scroller);
        const headerAligns = [...el.querySelectorAll("th")].map(
          (th) => window.getComputedStyle(th).textAlign,
        );
        return { overflowX: style.overflowX, shadow: style.boxShadow, border: style.borderTopWidth, headerAligns };
      });
      expect(tableChrome).toEqual({
        overflowX: "auto",
        shadow: "none",
        border: "0px",
        headerAligns: ["left", "right", "center"],
      });

      const boxes = assistant.getByRole("checkbox");
      await expect(boxes).toHaveCount(2);
      await expect(boxes.nth(0)).toHaveAttribute("aria-checked", "true");
      await expect(boxes.nth(1)).toHaveAttribute("aria-checked", "false");
      await expect(assistant.locator("input")).toHaveCount(0);

      const quote = assistant.locator("blockquote");
      await expect(quote).toBeVisible();
      const quoteRule = await quote.evaluate((el) => {
        const style = window.getComputedStyle(el);
        return { left: style.borderLeftWidth, top: style.borderTopWidth, background: style.backgroundColor };
      });
      expect(quoteRule).toEqual({ left: "1px", top: "0px", background: "rgba(0, 0, 0, 0)" });

      const pre = assistant.locator("pre");
      await expect(pre).toBeVisible();
      await expect(pre.locator("code")).toHaveText(CODE_SOURCE);
      const block = pre.locator("..");
      await expect(block.getByText("rust", { exact: true })).toBeVisible();
      const blockChrome = await block.evaluate((el) => {
        const style = window.getComputedStyle(el);
        const pre = el.querySelector("pre") as HTMLElement;
        const preStyle = window.getComputedStyle(pre);
        return {
          border: style.borderTopWidth,
          shadow: style.boxShadow,
          preBorder: preStyle.borderTopWidth,
          preShadow: preStyle.boxShadow,
          whiteSpace: preStyle.whiteSpace,
          overflowX: preStyle.overflowX,
        };
      });
      // 代码块只有外层一道发丝线，内部 pre 不再套框，避免“卡片套卡片”。
      expect(blockChrome).toEqual({
        border: "1px",
        shadow: "none",
        preBorder: "0px",
        preShadow: "none",
        whiteSpace: "pre",
        overflowX: "auto",
      });
      const syntaxKeywordColor = await resolveCssTokenColor(page, "--syntax-keyword", "color");
      await expect(pre.locator(".hljs-keyword").first()).toHaveCSS("color", syntaxKeywordColor);

      const link = assistant.getByRole("link", { name: "迁移文档" });
      await expect(link).toHaveAttribute("href", "https://example.com/migrate");

      await saveAcceptanceScreenshot(page, testInfo, `t031-markdown-${scheme}.png`);

      await block.getByRole("button", { name: "复制代码" }).click();
      await expect(block.getByRole("button", { name: "已复制" })).toBeVisible();
      // Windows 系统剪贴板读回时把 \n 转成 \r\n；写入参数逐字相等由 MarkdownContent.test.tsx 断言。
      const clipboard = await page.evaluate(() => navigator.clipboard.readText());
      expect(clipboard.replace(/\r\n/g, "\n")).toBe(CODE_SOURCE);
      await expect(block.getByRole("button", { name: "复制代码" })).toBeVisible({ timeout: 3_000 });

      const urlBefore = page.url();
      const pagesBefore = context.pages().length;
      await link.click();
      await link.click({ button: "middle" });
      await expect
        .poll(async () =>
          (await readInvokedCalls(page)).filter((call) => call.cmd === "plugin:opener|open_url"),
        )
        .toHaveLength(2);
      const openerCalls = (await readInvokedCalls(page)).filter((call) => call.cmd === "plugin:opener|open_url");
      for (const call of openerCalls) {
        expect(call.args).toMatchObject({ url: "https://example.com/migrate" });
      }
      expect(page.url()).toBe(urlBefore);
      expect(context.pages()).toHaveLength(pagesBefore);
      await expect(page.getByRole("alert")).toHaveCount(0);
      expectNoRuntimeErrors(errors);
    });
  });
}
