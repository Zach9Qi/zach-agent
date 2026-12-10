/** 将搜索输入规整为小写非空词元列表（按空白拆分）。 */
export function tokenizeQuery(query: string): string[] {
  return query
    .trim()
    .toLowerCase()
    .split(/\s+/)
    .filter((token) => token.length > 0);
}

/**
 * 多词 AND 匹配：全部词元均须出现在拼接语料（或其去空白紧凑串，兼容中文连写）中，大小写不敏感。
 * 空词元数组恒返回 true。
 */
export function matchesAllTokens(
  tokens: readonly string[],
  ...haystacks: ReadonlyArray<string | null | undefined>
): boolean {
  if (tokens.length === 0) return true;
  const corpus = haystacks
    .filter((item): item is string => typeof item === "string" && item.length > 0)
    .join(" ")
    .toLowerCase();
  const compactCorpus = corpus.replace(/\s+/g, "");
  return tokens.every((token) => corpus.includes(token) || compactCorpus.includes(token));
}

/** `tokenizeQuery` 与 `matchesAllTokens` 的组合便捷入口。 */
export function matchesQuery(
  query: string,
  ...haystacks: ReadonlyArray<string | null | undefined>
): boolean {
  return matchesAllTokens(tokenizeQuery(query), ...haystacks);
}
