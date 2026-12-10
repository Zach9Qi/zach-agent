// @vitest-environment node
import { describe, expect, it } from "vitest";

import { matchesAllTokens, matchesQuery, tokenizeQuery } from "./search-query";

describe("search-query 纯检索辅助", () => {
  it("tokenizeQuery 裁剪空白、转小写并按多空白分词", () => {
    expect(tokenizeQuery("   ")).toEqual([]);
    expect(tokenizeQuery("  Claude   SONNET\t4.5  ")).toEqual(["claude", "sonnet", "4.5"]);
  });

  it("matchesAllTokens 与 matchesQuery 支持多词 AND、空值忽略与中文去空白连写命中", () => {
    expect(matchesAllTokens([], "anything")).toBe(true);
    expect(matchesQuery("   ", "anything")).toBe(true);
    expect(matchesQuery("openai gpt-5", "OpenAI 官方", null, undefined, "gpt-5-mini")).toBe(true);
    expect(matchesQuery("openai claude", "OpenAI 官方", "gpt-5")).toBe(false);
    // 兼容中文词段跨空格连写查询。
    expect(matchesQuery("模型广场", "模型 广场")).toBe(true);
  });
});
