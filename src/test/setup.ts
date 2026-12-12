import { afterEach } from "vitest";

// 仅在 jsdom 环境下加载 jest-dom 断言与 React Testing Library 卸载钩子，
// 让声明了 `// @vitest-environment node` 的纯逻辑单测跳过 DOM 测试库初始化开销。
if (typeof document !== "undefined") {
  await import("@testing-library/jest-dom/vitest");
  const { cleanup } = await import("@testing-library/react");
  // Testing Library 只在存在全局 afterEach 时自动卸载组件；关闭 vitest globals 后需要手动注册。
  afterEach(() => {
    cleanup();
  });
}
