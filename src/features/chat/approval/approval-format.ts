/** 去除文案中的 Markdown 反引号，供 title / sr-only / aria-describedby 等纯文本属性使用。 */
export function stripInlineBackticks(text: string): string {
  return text.replace(/`/g, "");
}
