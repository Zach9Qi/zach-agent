// 静态按需注册 14 种高频工程语言并提供扩展名/文件名/Markdown fence 标签映射（T-096）。
import { createLowlight } from "lowlight";
import bash from "highlight.js/lib/languages/bash";
import css from "highlight.js/lib/languages/css";
import diff from "highlight.js/lib/languages/diff";
import ini from "highlight.js/lib/languages/ini";
import javascript from "highlight.js/lib/languages/javascript";
import json from "highlight.js/lib/languages/json";
import markdown from "highlight.js/lib/languages/markdown";
import powershell from "highlight.js/lib/languages/powershell";
import python from "highlight.js/lib/languages/python";
import rust from "highlight.js/lib/languages/rust";
import sql from "highlight.js/lib/languages/sql";
import typescript from "highlight.js/lib/languages/typescript";
import xml from "highlight.js/lib/languages/xml";
import yaml from "highlight.js/lib/languages/yaml";

export const REGISTERED_LANGUAGES = [
  "rust",
  "typescript",
  "javascript",
  "json",
  "ini",
  "markdown",
  "css",
  "python",
  "bash",
  "powershell",
  "yaml",
  "xml",
  "sql",
  "diff",
] as const;

export type HighlightLanguage = (typeof REGISTERED_LANGUAGES)[number];

export const syntaxLowlight = createLowlight({
  rust,
  typescript,
  javascript,
  json,
  ini,
  markdown,
  css,
  python,
  bash,
  powershell,
  yaml,
  xml,
  sql,
  diff,
});

const ALIAS_TO_LANGUAGE: Readonly<Record<string, HighlightLanguage>> = {
  rust: "rust",
  rs: "rust",
  typescript: "typescript",
  ts: "typescript",
  tsx: "typescript",
  mts: "typescript",
  cts: "typescript",
  javascript: "javascript",
  js: "javascript",
  jsx: "javascript",
  mjs: "javascript",
  cjs: "javascript",
  json: "json",
  jsonc: "json",
  jsonl: "json",
  toml: "ini",
  ini: "ini",
  conf: "ini",
  env: "ini",
  markdown: "markdown",
  md: "markdown",
  mdx: "markdown",
  css: "css",
  scss: "css",
  python: "python",
  py: "python",
  pyi: "python",
  bash: "bash",
  sh: "bash",
  zsh: "bash",
  shell: "bash",
  shellsession: "bash",
  powershell: "powershell",
  ps1: "powershell",
  psm1: "powershell",
  psd1: "powershell",
  pwsh: "powershell",
  yaml: "yaml",
  yml: "yaml",
  xml: "xml",
  html: "xml",
  htm: "xml",
  svg: "xml",
  xhtml: "xml",
  sql: "sql",
  diff: "diff",
  patch: "diff",
};

const SPECIAL_BASENAME_TO_LANGUAGE: Readonly<Record<string, HighlightLanguage>> = {
  dockerfile: "bash",
  makefile: "bash",
  gnumakefile: "bash",
  justfile: "bash",
  ".bashrc": "bash",
  ".zshrc": "bash",
  ".profile": "bash",
  ".gitignore": "ini",
  ".editorconfig": "ini",
};

/**
 * 根据文件名/路径或 Markdown fence 信息串解析已注册语言名；未识别则返回 null 走纯文本。
 */
export function resolveHighlightLanguage(hint?: string | null): HighlightLanguage | null {
  if (!hint) return null;
  const trimmed = hint.trim().toLowerCase();
  if (!trimmed) return null;

  // 仅当输入不含路径分隔符时按语言/fence 首词匹配，防止 "rust notes/app.ts" 被首目录误判。
  if (!trimmed.includes("/") && !trimmed.includes("\\")) {
    const firstToken = trimmed.split(/\s+/)[0] ?? "";
    if (Object.hasOwn(ALIAS_TO_LANGUAGE, firstToken)) {
      return ALIAS_TO_LANGUAGE[firstToken] ?? null;
    }
  }

  // 按路径提取基名与扩展名，兼容 Windows 反斜杠与 POSIX 斜杠。
  const slashIdx = Math.max(trimmed.lastIndexOf("/"), trimmed.lastIndexOf("\\"));
  const baseName = slashIdx >= 0 ? trimmed.slice(slashIdx + 1) : trimmed;
  if (!baseName) return null;

  if (Object.hasOwn(SPECIAL_BASENAME_TO_LANGUAGE, baseName)) {
    return SPECIAL_BASENAME_TO_LANGUAGE[baseName] ?? null;
  }

  const dotIdx = baseName.lastIndexOf(".");
  if (dotIdx > 0 && dotIdx < baseName.length - 1) {
    const ext = baseName.slice(dotIdx + 1);
    if (Object.hasOwn(ALIAS_TO_LANGUAGE, ext)) {
      return ALIAS_TO_LANGUAGE[ext] ?? null;
    }
  }

  return null;
}
