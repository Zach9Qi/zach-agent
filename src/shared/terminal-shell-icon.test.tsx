import { render } from "@testing-library/react";
import { describe, expect, it } from "vitest";

import type { TerminalShellPreference } from "@/types/ipc-terminal";

import { TerminalShellIcon, type TerminalShellIconKind } from "./terminal-shell-icon";

const BRAND_SHELLS = [
  "pwsh",
  "windowsPowerShell",
  "gitBash",
  "bash",
  "zsh",
] as const satisfies readonly TerminalShellPreference[];

const NEUTRAL_SHELLS = ["auto", "sh"] as const satisfies readonly TerminalShellIconKind[];

const HARDCODED_COLOR = /#[0-9a-fA-F]{3,8}\b|rgb\(|hsl\(/;

describe("TerminalShellIcon 受控终端图标原语", () => {
  it.each(BRAND_SHELLS)("%s 渲染单一构建期内联的官方彩色 logo SVG", (shell) => {
    const { container } = render(<TerminalShellIcon shell={shell} size={16} />);
    const svgs = [...container.querySelectorAll(`svg[data-terminal-shell-icon="${shell}"]`)];
    expect(svgs).toHaveLength(1);
    const svg = svgs[0];
    expect(svg).toHaveAttribute("aria-hidden", "true");
    expect(svg).toHaveAttribute("width", "16");
    expect(svg).toHaveAttribute("height", "16");
    expect(svg?.querySelector("path")).not.toBeNull();
    expect(svg?.querySelector("image")).toBeNull();
    expect(svg?.innerHTML).not.toMatch(/href="https?:/);
    expect(svg?.innerHTML).toMatch(HARDCODED_COLOR);
  });

  it("PowerShell 7 与 Windows PowerShell 5.1 使用不同的官方图标（黑底 vs 蓝底）", () => {
    const { container: pwsh } = render(<TerminalShellIcon shell="pwsh" />);
    const { container: ps51 } = render(<TerminalShellIcon shell="windowsPowerShell" />);
    expect(pwsh.innerHTML).toMatch(/#0c131b/i);
    expect(ps51.innerHTML).toMatch(/#5391fe/i);
  });

  it("含 linearGradient 与 href 引用的图标多实例渲染时各自隔离渐变 id", () => {
    const { container } = render(
      <>
        <TerminalShellIcon shell="pwsh" />
        <TerminalShellIcon shell="pwsh" />
        <TerminalShellIcon shell="windowsPowerShell" />
        <TerminalShellIcon shell="windowsPowerShell" />
      </>,
    );
    const gradients = [...container.querySelectorAll("linearGradient[id]")];
    expect(gradients).toHaveLength(8);
    const ids = gradients.map((el) => el.getAttribute("id") ?? "");
    expect(new Set(ids).size).toBe(8);

    const idSet = new Set(ids);
    for (const id of ids) {
      expect(container.querySelector(`[fill="url(#${CSS.escape(id)})"]`)).not.toBeNull();
    }
    // Windows PowerShell 5.1 含 <linearGradient href="#..."> 链式引用，作用域化后必须仍指向存在的渐变 id。
    const hrefTargets = gradients
      .map((el) => el.getAttribute("href") ?? el.getAttribute("xlink:href"))
      .filter((href): href is string => href !== null);
    expect(hrefTargets).toHaveLength(2);
    for (const target of hrefTargets) {
      expect(target.startsWith("#")).toBe(true);
      expect(idSet.has(target.slice(1))).toBe(true);
    }
  });

  it.each(NEUTRAL_SHELLS)("%s 沿用 lucide 中性 Terminal 图标，不含硬编码色值", (shell) => {
    const { container } = render(<TerminalShellIcon shell={shell} size={16} />);
    const svg = container.querySelector(`svg[data-terminal-shell-icon="${shell}"]`);
    expect(svg).not.toBeNull();
    expect(svg).toHaveAttribute("aria-hidden", "true");
    expect(svg).toHaveAttribute("width", "16");
    expect(svg).toHaveAttribute("stroke", "currentColor");
    expect(svg?.outerHTML ?? "").not.toMatch(HARDCODED_COLOR);
  });
});
