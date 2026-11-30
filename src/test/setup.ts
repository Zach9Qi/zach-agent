import "@testing-library/jest-dom/vitest";
import { cleanup } from "@testing-library/react";
import { afterEach } from "vitest";

// Testing Library 只在存在全局 afterEach 时自动卸载组件；关闭 vitest globals 后需要手动注册。
afterEach(() => {
  cleanup();
});
