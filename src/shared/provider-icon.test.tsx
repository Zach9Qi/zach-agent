import { render } from "@testing-library/react";
import { describe, expect, it } from "vitest";

import { ProviderIcon } from "./provider-icon";

describe("ProviderIcon 厂商标识原语", () => {
  it("含 linearGradient 的彩色 logo 多实例渲染时各自隔离渐变 id，避免隐藏副本导致不可见", () => {
    const { container } = render(
      <>
        <ProviderIcon preset="dashscope" />
        <ProviderIcon preset="dashscope" />
        <ProviderIcon preset="zhipu" />
        <ProviderIcon preset="zhipu" />
      </>,
    );
    const gradients = [...container.querySelectorAll("linearGradient[id]")];
    expect(gradients).toHaveLength(4);
    const ids = gradients.map((el) => el.getAttribute("id"));
    expect(new Set(ids).size).toBe(4);
    for (const id of ids) {
      expect(container.querySelector(`[fill="url(#${CSS.escape(id ?? "")})"]`)).not.toBeNull();
    }
  });
});
