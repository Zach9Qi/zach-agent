/** 跨端 IPC TypeScript 契约同步与零漂移校验脚本（ADR-0029 第 3 节）。 */
import { spawnSync } from "node:child_process";
import {
  existsSync,
  mkdirSync,
  mkdtempSync,
  readdirSync,
  readFileSync,
  rmSync,
  writeFileSync,
} from "node:fs";
import { tmpdir } from "node:os";
import { dirname, join, resolve } from "node:path";
import { fileURLToPath } from "node:url";

export const IPC_DOMAINS = [
  "common",
  "app-info",
  "chat",
  "policy",
  "provider",
  "terminal",
] as const;

export type IpcDomain = (typeof IPC_DOMAINS)[number];

export const MAX_GENERATED_LINES = 500;

const GENERATED_HEADER = "// 由 `bun run ipc:sync` 从 crates/runtime-dto 自动生成，不要手改。";

const HANDWRITTEN_ALIAS_SOURCES: Readonly<Record<string, string>> = {
  Platform: "./ipc-common",
  BuiltInProviderPresetId: "./ipc-provider",
  ToolCallStatus: "./ipc-chat",
  TraceStepStatus: "./ipc-chat",
};

const SCRIPT_DIR = dirname(fileURLToPath(import.meta.url));
const REPO_ROOT = resolve(SCRIPT_DIR, "..");
const DEFAULT_OUTPUT_DIR = resolve(REPO_ROOT, "src", "types");

interface ParsedBinding {
  name: string;
  body: string;
}

interface CliOptions {
  checkOnly: boolean;
  bindingsDir?: string;
  outputDir: string;
}

function parseCliArgs(argv: readonly string[]): CliOptions {
  const opts: CliOptions = {
    checkOnly: false,
    outputDir: DEFAULT_OUTPUT_DIR,
  };
  for (let i = 0; i < argv.length; i += 1) {
    const arg = argv[i];
    if (arg === "--check") {
      opts.checkOnly = true;
    } else if (arg === "--bindings-dir" && i + 1 < argv.length) {
      opts.bindingsDir = resolve(argv[++i] ?? "");
    } else if (arg === "--output-dir" && i + 1 < argv.length) {
      opts.outputDir = resolve(argv[++i] ?? DEFAULT_OUTPUT_DIR);
    } else {
      throw new Error(`未知参数：${arg}`);
    }
  }
  return opts;
}

/** 剥离单行注释与块注释（含 ts-rs 导出的 JSDoc），同时保持字符串字面量原样不被误伤。 */
function stripTsComments(source: string): string {
  let out = "";
  let i = 0;
  while (i < source.length) {
    const ch = source[i] ?? "";
    const next = source[i + 1] ?? "";
    if (ch === '"' || ch === "'" || ch === "`") {
      const quote = ch;
      out += ch;
      i += 1;
      while (i < source.length) {
        const c = source[i] ?? "";
        out += c;
        i += 1;
        if (c === "\\" && i < source.length) {
          out += source[i] ?? "";
          i += 1;
        } else if (c === quote) {
          break;
        }
      }
      continue;
    }
    if (ch === "/" && next === "/") {
      while (i < source.length && source[i] !== "\n") i += 1;
      continue;
    }
    if (ch === "/" && next === "*") {
      i += 2;
      while (i < source.length) {
        if (source[i] === "*" && source[i + 1] === "/") {
          i += 2;
          break;
        }
        i += 1;
      }
      continue;
    }
    out += ch;
    i += 1;
  }
  return out;
}

/** 提取代码中的所有标识符（自动跳过字符串字面量），用于导入解析与禁词校验。 */
function collectIdentifiers(code: string): Set<string> {
  const ids = new Set<string>();
  let i = 0;
  while (i < code.length) {
    const ch = code[i] ?? "";
    if (ch === '"' || ch === "'" || ch === "`") {
      const quote = ch;
      i += 1;
      while (i < code.length) {
        const c = code[i] ?? "";
        i += 1;
        if (c === "\\") {
          i += 1;
        } else if (c === quote) {
          break;
        }
      }
      continue;
    }
    if (/[A-Za-z_$]/.test(ch)) {
      const start = i;
      i += 1;
      while (i < code.length && /[A-Za-z0-9_$]/.test(code[i] ?? "")) i += 1;
      ids.add(code.slice(start, i));
      continue;
    }
    i += 1;
  }
  return ids;
}

/** 按顶层分隔符切分表达式（忽略括号与字符串内的分隔符）。 */
function splitTopLevel(expr: string, delimiter: string): string[] {
  const parts: string[] = [];
  let depth = 0;
  let angle = 0;
  let quote: string | null = null;
  let start = 0;
  for (let i = 0; i < expr.length; i += 1) {
    const ch = expr[i] ?? "";
    if (quote) {
      if (ch === "\\") {
        i += 1;
      } else if (ch === quote) {
        quote = null;
      }
      continue;
    }
    if (ch === '"' || ch === "'" || ch === "`") {
      quote = ch;
      continue;
    }
    if (ch === "{" || ch === "(" || ch === "[") depth += 1;
    else if (ch === "}" || ch === ")" || ch === "]") depth = Math.max(0, depth - 1);
    else if (ch === "<" && depth === 0) angle += 1;
    else if (ch === ">" && depth === 0) angle = Math.max(0, angle - 1);
    else if (ch === delimiter && depth === 0 && angle === 0) {
      parts.push(expr.slice(start, i));
      start = i + 1;
    }
  }
  parts.push(expr.slice(start));
  return parts;
}

function normalizeWhitespace(text: string): string {
  let out = "";
  let inSpace = false;
  let quote: string | null = null;
  for (let i = 0; i < text.length; i += 1) {
    const ch = text[i] ?? "";
    if (quote) {
      out += ch;
      if (ch === "\\" && i + 1 < text.length) {
        out += text[++i] ?? "";
      } else if (ch === quote) {
        quote = null;
      }
      continue;
    }
    if (ch === '"' || ch === "'" || ch === "`") {
      quote = ch;
      inSpace = false;
      out += ch;
      continue;
    }
    if (/\s/.test(ch)) {
      if (!inSpace && out.length > 0) {
        out += " ";
        inSpace = true;
      }
    } else {
      inSpace = false;
      out += ch;
    }
  }
  return out.trim();
}

/** 解析单个 ts-rs 产出的 `.ts` 文件，返回类型名与归一化后的右值类型表达式。 */
function parseBindingFile(filePath: string, rawContent: string): ParsedBinding {
  const withoutComments = stripTsComments(rawContent.replace(/\r\n/g, "\n"));
  const withoutImports = withoutComments
    .split("\n")
    .filter((line) => !/^\s*import\s+type\b/.test(line))
    .join("\n")
    .trim();
  const normalized = normalizeWhitespace(withoutImports);
  const match = /^export\s+type\s+([A-Za-z_][A-Za-z0-9_]*)\s*=\s*([\s\S]+);$/.exec(normalized);
  if (!match?.[1] || !match[2]) {
    throw new Error(`无法解析 ts-rs 导出文件 ${filePath}：${normalized.slice(0, 120)}`);
  }
  return { name: match[1], body: match[2].trim() };
}

function formatObjectLiteral(rawObj: string): string {
  const inner = rawObj.slice(1, -1).trim();
  if (!inner) return "{}";
  const fields = splitTopLevel(inner, ",")
    .map((f) => f.trim())
    .filter(Boolean);
  if (fields.length === 0) return "{}";
  const compact = `{ ${fields.join("; ")} }`;
  if (fields.length <= 3 && compact.length <= 96 && !fields.some((f) => f.includes("{"))) {
    return compact;
  }
  return `{\n${fields.map((f) => `  ${f};`).join("\n")}\n}`;
}

function formatTypeDeclaration(name: string, body: string): string {
  const singleLine = `export type ${name} = ${body};`;
  const unionParts = splitTopLevel(body, "|").map((p) => p.trim()).filter(Boolean);
  if (unionParts.length > 1) {
    if (singleLine.length <= 100 && !unionParts.some((p) => p.startsWith("{"))) {
      return singleLine;
    }
    const formattedBranches = unionParts.map((branch) => {
      if (branch.startsWith("{") && branch.endsWith("}")) {
        const inner = branch.slice(1, -1).trim();
        const fields = splitTopLevel(inner, ",")
          .map((f) => f.trim())
          .filter(Boolean);
        return `{ ${fields.join("; ")} }`;
      }
      return branch;
    });
    return `export type ${name} =\n${formattedBranches.map((b) => `  | ${b}`).join("\n")};`;
  }

  const intersectionParts = splitTopLevel(body, "&").map((p) => p.trim()).filter(Boolean);
  if (intersectionParts.length > 1) {
    const formatted = intersectionParts.map((part) =>
      part.startsWith("{") && part.endsWith("}") ? formatObjectLiteral(part) : part,
    );
    return `export type ${name} = ${formatted.join(" & ")};`;
  }

  if (body.startsWith("{") && body.endsWith("}")) {
    return `export type ${name} = ${formatObjectLiteral(body)};`;
  }

  return singleLine;
}

function collapseInlinedDomainUnions(bindings: readonly ParsedBinding[]): ParsedBinding[] {
  const bodyToName = new Map<string, string>();
  for (const item of bindings) {
    if (splitTopLevel(item.body, "|").length > 1) {
      bodyToName.set(item.body, item.name);
    }
  }
  return bindings.map((item) => {
    const parts = splitTopLevel(item.body, "&").map((p) => p.trim());
    if (parts.length <= 1) return item;
    let changed = false;
    const replaced = parts.map((part) => {
      if (part.startsWith("(") && part.endsWith(")")) {
        const unwrapped = part.slice(1, -1).trim();
        const target = bodyToName.get(unwrapped);
        if (target && target !== item.name) {
          changed = true;
          return target;
        }
      }
      return part;
    });
    return changed ? { name: item.name, body: replaced.join(" & ") } : item;
  });
}

function formatImportLine(source: string, names: readonly string[]): string {
  const sorted = [...names].sort();
  const single = `import type { ${sorted.join(", ")} } from "${source}";`;
  if (single.length <= 100) return single;
  return `import type {\n${sorted.map((n) => `  ${n},`).join("\n")}\n} from "${source}";`;
}

export function domainFileName(domain: IpcDomain): string {
  return `ipc-${domain}.generated.ts`;
}

/** 从 ts-rs 导出的分域目录聚合渲染 6 份确定性 `ipc-*.generated.ts` 内容，并强制校验零 `bigint`/零 `any`/≤ 500 行。 */
export function renderDomainFilesFromBindings(bindingsDir: string): Record<IpcDomain, string> {
  if (!existsSync(bindingsDir)) {
    throw new Error(`ts-rs 绑定目录不存在：${bindingsDir}`);
  }
  const knownDomains = new Set<string>(IPC_DOMAINS);
  for (const entry of readdirSync(bindingsDir, { withFileTypes: true })) {
    if (!entry.isDirectory() || !knownDomains.has(entry.name)) {
      throw new Error(
        `ts-rs 绑定目录中存在未登记条目 "${entry.name}"（所有导出类型必须显式声明 export_to = "<domain>/"，允许域：${IPC_DOMAINS.join(", ")}）`,
      );
    }
  }

  const perDomain = new Map<IpcDomain, ParsedBinding[]>();
  const symbolToDomain = new Map<string, IpcDomain>();

  for (const domain of IPC_DOMAINS) {
    const dir = join(bindingsDir, domain);
    if (!existsSync(dir)) {
      throw new Error(`缺少域 "${domain}" 的 ts-rs 导出目录：${dir}`);
    }
    const tsFiles = readdirSync(dir)
      .filter((name) => name.endsWith(".ts"))
      .sort();
    if (tsFiles.length === 0) {
      throw new Error(`域 "${domain}" 未导出任何 .ts 绑定文件`);
    }
    const parsed: ParsedBinding[] = [];
    for (const file of tsFiles) {
      const fullPath = join(dir, file);
      const item = parseBindingFile(fullPath, readFileSync(fullPath, "utf-8"));
      const existingDomain = symbolToDomain.get(item.name);
      if (existingDomain) {
        throw new Error(`类型名 "${item.name}" 同时出现在域 "${existingDomain}" 与 "${domain}"`);
      }
      symbolToDomain.set(item.name, domain);
      parsed.push(item);
    }
    parsed.sort((a, b) => a.name.localeCompare(b.name));
    perDomain.set(domain, collapseInlinedDomainUnions(parsed));
  }

  const outputs = {} as Record<IpcDomain, string>;
  for (const domain of IPC_DOMAINS) {
    const bindings = perDomain.get(domain) ?? [];
    const localNames = new Set(bindings.map((b) => b.name));
    const importsBySource = new Map<string, Set<string>>();

    for (const item of bindings) {
      const ids = collectIdentifiers(item.body);
      if (ids.has("bigint")) {
        throw new Error(`检测到禁止的 bigint 类型：${domain}/${item.name}`);
      }
      if (ids.has("any")) {
        throw new Error(`检测到禁止的 any 类型：${domain}/${item.name}`);
      }
      for (const id of ids) {
        if (localNames.has(id)) continue;
        const ownerDomain = symbolToDomain.get(id);
        let importSource: string | undefined;
        if (ownerDomain && ownerDomain !== domain) {
          importSource = `./ipc-${ownerDomain}.generated`;
        } else if (id in HANDWRITTEN_ALIAS_SOURCES) {
          importSource = HANDWRITTEN_ALIAS_SOURCES[id];
        }
        if (importSource) {
          let bucket = importsBySource.get(importSource);
          if (!bucket) {
            bucket = new Set();
            importsBySource.set(importSource, bucket);
          }
          bucket.add(id);
        }
      }
    }

    const importLines = [...importsBySource.entries()]
      .sort(([a], [b]) => a.localeCompare(b))
      .map(([src, names]) => formatImportLine(src, [...names]));

    const declBlocks = bindings.map((item) => formatTypeDeclaration(item.name, item.body));
    const sections = [GENERATED_HEADER];
    if (importLines.length > 0) {
      sections.push(importLines.join("\n"));
    }
    sections.push(declBlocks.join("\n\n"));

    const content = `${sections.join("\n\n")}\n`;
    const lineCount = content.split("\n").length - 1;
    if (lineCount > MAX_GENERATED_LINES) {
      throw new Error(
        `生成文件 ${domainFileName(domain)} 达 ${lineCount} 行，超过上限 ${MAX_GENERATED_LINES} 行`,
      );
    }
    outputs[domain] = content;
  }

  return outputs;
}

export function diffGeneratedFiles(
  expected: Readonly<Record<IpcDomain, string>>,
  outputDir: string,
): string[] {
  const issues: string[] = [];
  for (const domain of IPC_DOMAINS) {
    const fileName = domainFileName(domain);
    const targetPath = join(outputDir, fileName);
    if (!existsSync(targetPath)) {
      issues.push(`缺少生成文件：${fileName}`);
      continue;
    }
    const actual = readFileSync(targetPath, "utf-8");
    const want = expected[domain];
    if (actual !== want) {
      const actualLines = actual.split("\n");
      const wantLines = want.split("\n");
      const maxLen = Math.max(actualLines.length, wantLines.length);
      let firstDiff = 1;
      for (let i = 0; i < maxLen; i += 1) {
        if (actualLines[i] !== wantLines[i]) {
          firstDiff = i + 1;
          break;
        }
      }
      issues.push(
        `${fileName} 已漂移（第 ${firstDiff} 行不一致，实际 ${actualLines.length - 1} 行 vs 期望 ${wantLines.length - 1} 行）`,
      );
    }
  }
  return issues;
}

export function writeGeneratedFiles(
  expected: Readonly<Record<IpcDomain, string>>,
  outputDir: string,
): void {
  mkdirSync(outputDir, { recursive: true });
  for (const domain of IPC_DOMAINS) {
    writeFileSync(join(outputDir, domainFileName(domain)), expected[domain], "utf-8");
  }
}

function exportBindingsViaCargo(tempDir: string): void {
  const result = spawnSync(
    "cargo",
    ["test", "-p", "runtime-dto", "--features", "ts-export", "export_bindings"],
    {
      cwd: REPO_ROOT,
      env: { ...process.env, TS_RS_EXPORT_DIR: tempDir },
      encoding: "utf-8",
    },
  );
  if (result.error) {
    throw new Error(`执行 cargo test 失败：${result.error.message}`);
  }
  if (result.status !== 0) {
    const tail = `${result.stdout ?? ""}\n${result.stderr ?? ""}`.trim().slice(-2000);
    throw new Error(`cargo test export_bindings 退出码 ${String(result.status)}：\n${tail}`);
  }
}

export function runCli(argv: readonly string[]): number {
  const opts = parseCliArgs(argv);
  let tempDir: string | null = null;
  try {
    const bindingsDir = opts.bindingsDir ?? (() => {
      tempDir = mkdtempSync(join(tmpdir(), "zach-agent-ipc-bindings-"));
      exportBindingsViaCargo(tempDir);
      return tempDir;
    })();

    const rendered = renderDomainFilesFromBindings(bindingsDir);

    if (opts.checkOnly) {
      const issues = diffGeneratedFiles(rendered, opts.outputDir);
      if (issues.length > 0) {
        process.stderr.write(
          `IPC TS 契约校验失败（请运行 bun run ipc:sync 同步）：\n${issues.map((m) => `  - ${m}`).join("\n")}\n`,
        );
        return 1;
      }
      process.stdout.write(`IPC TS 契约校验一致（共 ${IPC_DOMAINS.length} 份分域文件）。\n`);
      return 0;
    }

    writeGeneratedFiles(rendered, opts.outputDir);
    const summary = IPC_DOMAINS.map((d) => {
      const lines = rendered[d].split("\n").length - 1;
      return `${domainFileName(d)}=${lines}行`;
    }).join(", ");
    process.stdout.write(`已同步 6 份 IPC TS 契约文件：${summary}\n`);
    return 0;
  } finally {
    if (tempDir) {
      rmSync(tempDir, { recursive: true, force: true });
    }
  }
}

function isDirectEntry(): boolean {
  const entry = process.argv[1];
  if (!entry) return false;
  return resolve(entry) === fileURLToPath(import.meta.url);
}

if (isDirectEntry()) {
  try {
    const code = runCli(process.argv.slice(2));
    if (code !== 0) process.exitCode = code;
  } catch (err: unknown) {
    const msg = err instanceof Error ? err.message : String(err);
    process.stderr.write(`同步 IPC TS 契约失败：${msg}\n`);
    process.exitCode = 1;
  }
}
