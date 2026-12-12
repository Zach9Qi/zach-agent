// @vitest-environment node
// 前端静态卫生守卫（从原 layering.test.ts 拆分独立）：
// 1) H-045：src/ 生产源码死导出与退化 barrel 死重导出棘轮（基线记在 harness/arch-baseline.json，只减不增）；
// 2) H-045：src/styles.css 零死 @utility、零孤儿 :root 变量与 @theme 语义 Token 消费棘轮；
// 3) 前端单测条件注册 AST 守卫（防仅改 src/**/*.test.* 时绕过条件跳过拦截）。
import ts from "typescript";
import { describe, expect, it } from "vitest";

import BASELINE from "../../harness/arch-baseline.json";
import STYLES_SOURCE from "../styles.css?raw";
import { findDisallowedConditionalTests } from "./conditional-test-guard";

const STYLE_PARTIAL_SOURCES = import.meta.glob<string>("/src/styles/*.css", {
  query: "?raw",
  import: "default",
  eager: true,
});
const ALL_STYLES_SOURCE = [
  STYLES_SOURCE,
  ...Object.entries(STYLE_PARTIAL_SOURCES)
    .sort(([a], [b]) => a.localeCompare(b))
    .map(([, content]) => content),
].join("\n");

const MODULE_EXTS = [".ts", ".tsx", ".mts", ".cts", ".js", ".jsx", ".mjs", ".cjs"];

const PRODUCTION_SRC_SOURCES = import.meta.glob<string>(
  [
    "/src/**/*.{ts,tsx,mts,cts,js,jsx,mjs,cjs}",
    "!/src/test/**",
    "!/src/**/tests/**",
    "!/src/**/*.test.*",
    "!/src/**/*.spec.*",
  ],
  { query: "?raw", import: "default", eager: true },
);

const SRC_UNIT_TEST_SOURCES = import.meta.glob<string>(["/src/**/*.test.{ts,tsx}"], {
  query: "?raw",
  import: "default",
  eager: true,
});

function readProductionSrcFiles(): Map<string, string> {
  const files = new Map<string, string>();
  for (const [key, content] of Object.entries(PRODUCTION_SRC_SOURCES)) {
    files.set(key.replace(/^\//, ""), content);
  }
  return files;
}

function normalizePosixPath(raw: string): string {
  const stack: string[] = [];
  for (const part of raw.split("/")) {
    if (!part || part === ".") continue;
    if (part === "..") stack.pop();
    else stack.push(part);
  }
  return stack.join("/");
}

function dirnamePosix(filePath: string): string {
  const slash = filePath.lastIndexOf("/");
  return slash === -1 ? "" : filePath.slice(0, slash);
}

function resolveLocalModule(
  fromFile: string,
  specifier: string,
  knownFiles: ReadonlySet<string>,
): string | null {
  let base: string;
  if (specifier.startsWith("@/")) {
    base = normalizePosixPath(`src/${specifier.slice(2)}`);
  } else if (specifier.startsWith(".")) {
    base = normalizePosixPath(`${dirnamePosix(fromFile)}/${specifier}`);
  } else {
    return null;
  }
  if (knownFiles.has(base)) return base;
  for (const ext of MODULE_EXTS) {
    if (knownFiles.has(`${base}${ext}`)) return `${base}${ext}`;
  }
  for (const ext of MODULE_EXTS) {
    if (knownFiles.has(`${base}/index${ext}`)) return `${base}/index${ext}`;
  }
  return null;
}

function isProductionSrcPath(path: string): boolean {
  const norm = path.replaceAll("\\", "/").replace(/^\//, "");
  if (!norm.startsWith("src/")) return false;
  if (norm.startsWith("src/test/") || norm.includes("/tests/")) return false;
  const base = norm.slice(norm.lastIndexOf("/") + 1);
  return !base.includes(".test.") && !base.includes(".spec.");
}

// ---- H-045（一）：前端死导出与退化 barrel 死重导出扫描 ----

interface ExportScanResult {
  /** 本地声明但零跨文件导入且零同文件引用的真正死导出（`file#name`）。 */
  deadExports: string[];
  /** `export { x } from "./sub"` 重导出但零跨文件生产导入的计数（`file -> count`）。 */
  deadReexportCounts: Record<string, number>;
}

interface ExportRecord {
  name: string;
  kind: "decl" | "reexport";
  node: ts.Node;
  sourceTarget?: string;
  sourceName?: string;
  isTypeOnly?: boolean;
}

interface StarReexportRecord {
  target: string;
  isTypeOnly: boolean;
}

const IPC_FACADE_FILE_RE = /^src\/types\/(ipc-[a-z0-9-]+)\.ts$/;

/** 仅允许 `src/types/ipc-<domain>.ts` 以纯类型重导出作为同域 `ipc-<domain>.generated.ts` 的契约门面，绝不放宽其他目录或跨域重导出。 */
function isSameDomainIpcGeneratedFacadeReexport(
  fromFile: string,
  targetFile: string | undefined,
  isTypeOnly: boolean,
): boolean {
  if (!isTypeOnly || !targetFile) return false;
  const match = IPC_FACADE_FILE_RE.exec(fromFile);
  if (!match?.[1]) return false;
  return targetFile === `src/types/${match[1]}.generated.ts`;
}

function isIdentifierReference(id: ts.Identifier): boolean {
  const p = id.parent;
  if (ts.isPropertyAccessExpression(p) && p.name === id) return false;
  if (ts.isPropertyAssignment(p) && p.name === id) return false;
  if (ts.isPropertySignature(p) && p.name === id) return false;
  if (ts.isMethodSignature(p) && p.name === id) return false;
  if (ts.isLabeledStatement(p) && p.label === id) return false;
  return true;
}

function scanDeadExports(files: ReadonlyMap<string, string>): ExportScanResult {
  const prodFiles = new Map<string, string>();
  for (const [file, content] of files) {
    if (isProductionSrcPath(file)) prodFiles.set(file, content);
  }
  const knownFiles = new Set(prodFiles.keys());
  const importedByOther = new Map<string, Set<string>>();
  // src/dev/ 不进生产包，不得跨层保活生产源码的死导出；src/dev/ 内部互引仍正常计入以检查样板页自身死导出。
  const recordImport = (fromFile: string, target: string, name: string): boolean => {
    if (fromFile.startsWith("src/dev/") && !target.startsWith("src/dev/")) return false;
    let set = importedByOther.get(target);
    if (!set) {
      set = new Set();
      importedByOther.set(target, set);
    }
    if (set.has(name)) return false;
    set.add(name);
    return true;
  };

  const parsed = new Map<string, { sf: ts.SourceFile; exports: ExportRecord[] }>();
  const starReexports = new Map<string, StarReexportRecord[]>();

  for (const [file, content] of prodFiles) {
    const kind =
      file.endsWith(".tsx") || file.endsWith(".jsx") ? ts.ScriptKind.TSX : ts.ScriptKind.TS;
    const sf = ts.createSourceFile(file, content, ts.ScriptTarget.Latest, true, kind);
    const exports: ExportRecord[] = [];

    sf.forEachChild((node) => {
      const mods = ts.canHaveModifiers(node) ? ts.getModifiers(node) : undefined;
      const isExport = mods?.some((m) => m.kind === ts.SyntaxKind.ExportKeyword) ?? false;
      const isDefault = mods?.some((m) => m.kind === ts.SyntaxKind.DefaultKeyword) ?? false;

      if (isExport) {
        if (
          ts.isFunctionDeclaration(node) ||
          ts.isClassDeclaration(node) ||
          ts.isEnumDeclaration(node) ||
          ts.isInterfaceDeclaration(node) ||
          ts.isTypeAliasDeclaration(node)
        ) {
          const name = isDefault ? "default" : node.name?.text;
          if (name) exports.push({ name, kind: "decl", node });
        } else if (ts.isVariableStatement(node)) {
          for (const decl of node.declarationList.declarations) {
            if (ts.isIdentifier(decl.name)) {
              exports.push({ name: decl.name.text, kind: "decl", node: decl });
            }
          }
        }
      }

      if (ts.isExportAssignment(node)) {
        exports.push({ name: "default", kind: "decl", node });
      }

      if (ts.isExportDeclaration(node)) {
        const target =
          node.moduleSpecifier && ts.isStringLiteral(node.moduleSpecifier)
            ? resolveLocalModule(file, node.moduleSpecifier.text, knownFiles)
            : null;
        if (node.exportClause && ts.isNamedExports(node.exportClause)) {
          for (const el of node.exportClause.elements) {
            const exportedName = el.name.text;
            const sourceName = (el.propertyName ?? el.name).text;
            if (target) {
              exports.push({
                name: exportedName,
                kind: "reexport",
                node: el,
                sourceTarget: target,
                sourceName,
                isTypeOnly: Boolean(node.isTypeOnly || el.isTypeOnly),
              });
            } else {
              exports.push({ name: exportedName, kind: "decl", node: el });
            }
          }
        } else if (!node.exportClause && target) {
          const targets = starReexports.get(file) ?? [];
          targets.push({ target, isTypeOnly: Boolean(node.isTypeOnly) });
          starReexports.set(file, targets);
        }
      }

      if (ts.isImportDeclaration(node) && ts.isStringLiteral(node.moduleSpecifier)) {
        const target = resolveLocalModule(file, node.moduleSpecifier.text, knownFiles);
        if (target && node.importClause) {
          if (node.importClause.name) recordImport(file, target, "default");
          const nb = node.importClause.namedBindings;
          if (nb) {
            if (ts.isNamespaceImport(nb)) {
              recordImport(file, target, "*");
            } else if (ts.isNamedImports(nb)) {
              for (const el of nb.elements) {
                recordImport(file, target, (el.propertyName ?? el.name).text);
              }
            }
          }
        }
      }
    });

    // 动态 import("./...") 视为使用目标模块的全部导出（如懒加载页面）
    const walkDynamicImports = (n: ts.Node): void => {
      if (
        ts.isCallExpression(n) &&
        n.expression.kind === ts.SyntaxKind.ImportKeyword &&
        n.arguments[0] &&
        ts.isStringLiteral(n.arguments[0])
      ) {
        const target = resolveLocalModule(file, n.arguments[0].text, knownFiles);
        if (target) recordImport(file, target, "*");
      }
      ts.forEachChild(n, walkDynamicImports);
    };
    walkDynamicImports(sf);
    parsed.set(file, { sf, exports });
  }

  // 定点传播：仅当 barrel 自身被外部生产代码消费时，才将对应具名或通配引用传递至源模块，
  // 防止无人引用的 `export * from "./helpers"` 或死具名重导出掩盖源模块死导出。
  let changed = true;
  while (changed) {
    changed = false;
    for (const [file, { exports }] of parsed) {
      const used = importedByOther.get(file);
      if (!used || used.size === 0) continue;
      const explicitNames = new Set(exports.map((e) => e.name));
      for (const exp of exports) {
        if (
          exp.kind === "reexport" &&
          exp.sourceTarget &&
          exp.sourceName &&
          (used.has("*") || used.has(exp.name))
        ) {
          if (recordImport(file, exp.sourceTarget, exp.sourceName)) changed = true;
        }
      }
      const stars = starReexports.get(file);
      if (stars) {
        for (const { target } of stars) {
          if (used.has("*")) {
            if (recordImport(file, target, "*")) changed = true;
          } else {
            for (const sym of used) {
              if (!explicitNames.has(sym) && sym !== "default") {
                if (recordImport(file, target, sym)) changed = true;
              }
            }
          }
        }
      }
    }
  }

  const deadExports: string[] = [];
  const deadReexportCounts: Record<string, number> = {};

  for (const [file, { sf, exports }] of [...parsed.entries()].sort(([a], [b]) => a.localeCompare(b))) {
    if (file === "src/main.tsx") continue;
    const used = importedByOther.get(file) ?? new Set<string>();
    const explicitNames = new Set(exports.map((e) => e.name));

    let deadReexports = 0;
    const stars = starReexports.get(file) ?? [];
    if (stars.length > 0 && !used.has("*")) {
      const forwardedSyms = [...used].filter((sym) => !explicitNames.has(sym) && sym !== "default");
      for (const star of stars) {
        if (isSameDomainIpcGeneratedFacadeReexport(file, star.target, star.isTypeOnly)) {
          continue;
        }
        const targetExportNames = new Set(
          (parsed.get(star.target)?.exports ?? []).map((e) => e.name),
        );
        const targetStars = starReexports.get(star.target) ?? [];
        const consumedViaStar =
          forwardedSyms.length > 0 &&
          (targetStars.length > 0 || forwardedSyms.some((sym) => targetExportNames.has(sym)));
        if (!consumedViaStar) {
          deadReexports += 1;
        }
      }
    }

    if (!used.has("*")) {
      for (const exp of exports) {
        if (used.has(exp.name)) continue;
        if (exp.kind === "reexport") {
          if (!isSameDomainIpcGeneratedFacadeReexport(file, exp.sourceTarget, Boolean(exp.isTypeOnly))) {
            deadReexports += 1;
          }
          continue;
        }
        if (exp.name === "default") {
          deadExports.push(`${file}#default`);
          continue;
        }
        let refsOutsideOwnDecl = 0;
        const countRefs = (n: ts.Node): void => {
          if (n === exp.node) return;
          if (ts.isIdentifier(n) && n.text === exp.name && isIdentifierReference(n)) {
            refsOutsideOwnDecl += 1;
          }
          ts.forEachChild(n, countRefs);
        };
        countRefs(sf);
        if (refsOutsideOwnDecl === 0) {
          deadExports.push(`${file}#${exp.name}`);
        }
      }
    }
    if (deadReexports > 0) {
      deadReexportCounts[file] = deadReexports;
    }
  }

  return { deadExports: deadExports.sort(), deadReexportCounts };
}

describe("前端死导出与退化 barrel 棘轮守卫（H-045）", () => {
  it("负向与正向样例：拦截零生产引用导出、死具名重导出与未消费 export *，放行同文件内部调用及实际消费的 export *", () => {
    const fake = new Map<string, string>([
      [
        "src/features/demo/helpers.ts",
        [
          "export const DEAD_CONST = 1;",
          "export function deadHelper() { return 2; }",
          "export const INTERNAL_LIMIT = 10;",
          "export function activeHelper(n: number) { return Math.min(n, INTERNAL_LIMIT); }",
          "export function forwardedHelper() { return 3; }",
        ].join("\n"),
      ],
      [
        "src/features/demo/barrel.ts",
        'export { activeHelper, DEAD_CONST } from "./helpers";\n',
      ],
      // 未被任何生产入口引用的 `export * from` 不得豁免源模块死导出，且自身记入死重导出
      ["src/features/demo/dead-star-barrel.ts", 'export * from "./helpers";\n'],
      // 被真实消费具名符号的 `export * from` 只放行被消费的 forwardedHelper，不放行 deadHelper/DEAD_CONST
      ["src/features/demo/live-star-barrel.ts", 'export * from "./helpers";\n'],
      [
        "src/features/demo/View.tsx",
        [
          'import { activeHelper } from "./helpers";',
          'import { forwardedHelper } from "./live-star-barrel";',
          "export function View() { return <div>{activeHelper(5) + forwardedHelper()}</div>; }",
        ].join("\n"),
      ],
      [
        "src/main.tsx",
        'import { View } from "./features/demo/View";\nexport const root = View;\n',
      ],
      // 测试文件与开发样板页里的引用均不计入生产消费
      [
        "src/features/demo/helpers.test.ts",
        'import { deadHelper } from "./helpers";\nexport const t = deadHelper;\n',
      ],
      [
        "src/dev/design-specimen/Scales.tsx",
        'import { DEAD_CONST, deadHelper } from "@/features/demo/helpers";\nexport default function Scales() { return [DEAD_CONST, deadHelper()]; }\n',
      ],
      [
        "src/app/App.tsx",
        'export const load = () => import("@/dev/design-specimen/Scales");\n',
      ],
    ]);

    // 让 App.tsx 成为已被 main.tsx 引用的合法入口，避免其自身导出干扰断言
    fake.set(
      "src/main.tsx",
      'import { load } from "./app/App";\nimport { View } from "./features/demo/View";\nexport const root = [View, load];\n',
    );

    const res = scanDeadExports(fake);
    expect(res.deadExports).toEqual([
      "src/features/demo/helpers.ts#DEAD_CONST",
      "src/features/demo/helpers.ts#deadHelper",
    ]);
    expect(res.deadReexportCounts).toEqual({
      "src/features/demo/barrel.ts": 2,
      "src/features/demo/dead-star-barrel.ts": 1,
    });
  });

  it("正反样例：仅放行 src/types/ipc-*.ts 对同域 *.generated.ts 的纯类型门面重导出，绝不放宽跨域/非类型/非 types 目录拦截", () => {
    const fake = new Map<string, string>([
      [
        "src/types/ipc-policy.generated.ts",
        [
          "export type InnerRule = { name: string };",
          "export type PolicyDto = { rules: InnerRule[] };",
        ].join("\n"),
      ],
      [
        "src/types/ipc-policy.ts",
        'export type { InnerRule, PolicyDto } from "./ipc-policy.generated";\n',
      ],
      [
        "src/types/ipc-demo.generated.ts",
        "export type DemoDto = { id: string };\n",
      ],
      [
        "src/types/ipc-demo.ts",
        'export type * from "./ipc-demo.generated";\n',
      ],
      // 负向 1：跨域重导出、非 generated 重导出、运行时值重导出、同文件死声明均必须被拦截
      [
        "src/types/ipc-chat.generated.ts",
        "export const RUNTIME_VAL = 1;\nexport type ChatDto = { ok: boolean };\n",
      ],
      [
        "src/types/ipc-chat.ts",
        [
          'export type { PolicyDto } from "./ipc-policy.generated";',
          'export type { InnerRule } from "./ipc-policy";',
          'export { RUNTIME_VAL } from "./ipc-chat.generated";',
          "export type DeadLocalAlias = string;",
          'export type * from "./ipc-chat.generated";',
        ].join("\n"),
      ],
      // 负向 2：src/types/ 之外目录即便命名相同也绝不放行
      [
        "src/features/demo/ipc-demo.generated.ts",
        "export type FeatureGen = { x: number };\n",
      ],
      [
        "src/features/demo/ipc-demo.ts",
        'export type * from "./ipc-demo.generated";\n',
      ],
      [
        "src/main.tsx",
        [
          'import type { ChatDto } from "./types/ipc-chat";',
          'import type { DemoDto } from "./types/ipc-demo";',
          'import type { PolicyDto } from "./types/ipc-policy";',
          "export const used: [PolicyDto, DemoDto, ChatDto] | null = null;",
        ].join("\n"),
      ],
    ]);

    const res = scanDeadExports(fake);
    expect(res.deadExports).toEqual([
      "src/features/demo/ipc-demo.generated.ts#FeatureGen",
      "src/types/ipc-chat.generated.ts#RUNTIME_VAL",
      "src/types/ipc-chat.ts#DeadLocalAlias",
    ]);
    expect(res.deadReexportCounts).toEqual({
      "src/features/demo/ipc-demo.ts": 1,
      "src/types/ipc-chat.ts": 3,
    });
  });

  it("真仓断言：零新增死导出且退化 barrel 重导出数严格受 arch-baseline.json 棘轮约束", () => {
    const res = scanDeadExports(readProductionSrcFiles());
    const allowedDead = new Set<string>(BASELINE.dead_exports ?? []);
    const unexpectedDead = res.deadExports.filter((item) => !allowedDead.has(item));
    expect(
      unexpectedDead,
      "新增了零生产引用的死导出（H-045）：请删除无用导出或确认调用方",
    ).toEqual([]);

    // 防止基线滞留已清理条目
    const liveSet = new Set(res.deadExports);
    const staleBaseline = [...allowedDead].filter((item) => !liveSet.has(item));
    expect(
      staleBaseline,
      "harness/arch-baseline.json#dead_exports 中存在已清理条目，请同步移除",
    ).toEqual([]);

    const reexportBaseline: Record<string, number> = BASELINE.dead_reexports ?? {};
    const overReexports: string[] = [];
    for (const [file, count] of Object.entries(res.deadReexportCounts)) {
      const limit = reexportBaseline[file] ?? 0;
      if (count > limit) {
        overReexports.push(`${file}: ${count} 个无生产引用的重导出（基线上限 ${limit}）`);
      }
    }
    expect(overReexports, "禁止新增无生产引用的 barrel 重导出（H-045）").toEqual([]);

    const staleReexports = Object.keys(reexportBaseline).filter(
      (file) => (res.deadReexportCounts[file] ?? 0) === 0,
    );
    expect(
      staleReexports,
      "harness/arch-baseline.json#dead_reexports 中存在已清零的条目，请同步移除",
    ).toEqual([]);
  });
});

// ---- H-045（二）：src/styles.css 零死 @utility、零孤儿 :root 变量与 @theme 语义 Token 消费守卫 ----

function stripCssComments(css: string): string {
  return css.replace(/\/\*[\s\S]*?\*\//g, "");
}

function extractCssBlockBody(css: string, header: string): string | null {
  const escaped = header.replace(/[.*+?^${}()|[\]\\]/g, "\\$&");
  const match = new RegExp(`(?:^|[\\s}])${escaped}\\s*\\{`).exec(css);
  if (!match) return null;
  const start = match.index + match[0].length;
  let depth = 1;
  for (let i = start; i < css.length; i += 1) {
    if (css[i] === "{") depth += 1;
    else if (css[i] === "}") depth -= 1;
    if (depth === 0) return css.slice(start, i);
  }
  return null;
}

function collectStringLiteralsFromTsAst(filePath: string, sourceText: string): string[] {
  const kind =
    filePath.endsWith(".tsx") || filePath.endsWith(".jsx") ? ts.ScriptKind.TSX : ts.ScriptKind.TS;
  const sf = ts.createSourceFile(filePath, sourceText, ts.ScriptTarget.Latest, true, kind);
  const literals: string[] = [];
  function visit(node: ts.Node): void {
    if (
      ts.isStringLiteral(node) ||
      ts.isNoSubstitutionTemplateLiteral(node) ||
      ts.isTemplateHead(node) ||
      ts.isTemplateMiddle(node) ||
      ts.isTemplateTail(node)
    ) {
      literals.push(node.text);
    }
    ts.forEachChild(node, visit);
  }
  visit(sf);
  return literals;
}

function utilityUsedInTokens(utilityName: string, tokens: readonly string[]): boolean {
  const functional = utilityName.endsWith("-*");
  const prefix = functional ? utilityName.slice(0, -1) : utilityName;
  for (const raw of tokens) {
    // 剥离 Tailwind 变体（如 hover:composer-fade、md:focus-visible:!composer-fade）与感叹号重要标记。
    const segs = raw.replace(/^!|!$/g, "").split(":");
    const base = (segs[segs.length - 1] ?? "").replace(/^[!-]/, "");
    if (functional) {
      if (base.startsWith(prefix) && base.length > prefix.length) return true;
    } else if (base === utilityName) {
      return true;
    }
  }
  return false;
}

function findUnusedCssUtilities(cssSrc: string, files: ReadonlyMap<string, string>): string[] {
  const strippedCss = stripCssComments(cssSrc);
  const utilities = [
    ...new Set(
      [...strippedCss.matchAll(/@utility\s+([A-Za-z0-9_-]+(?:-\*)?)\s*\{/g)].map(
        (m) => m[1] ?? "",
      ),
    ),
  ].filter(Boolean);
  if (utilities.length === 0) return [];

  const allTokens: string[] = [];
  for (const [file, content] of files) {
    if (!isProductionSrcPath(file) || file.startsWith("src/dev/")) continue;
    for (const lit of collectStringLiteralsFromTsAst(file, content)) {
      for (const tok of lit.split(/\s+/)) {
        if (tok) allTokens.push(tok);
      }
    }
  }
  return utilities.filter((name) => !utilityUsedInTokens(name, allTokens)).sort();
}

function hasExactCssVarRef(text: string, varName: string): boolean {
  const escaped = varName.replace(/[.*+?^${}()|[\]\\]/g, "\\$&");
  return new RegExp(`(?<![A-Za-z0-9_-])${escaped}(?![A-Za-z0-9_-])`).test(text);
}

function findOrphanRootVariables(cssSrc: string, files: ReadonlyMap<string, string>): string[] {
  const stripped = stripCssComments(cssSrc);
  const rootBody = extractCssBlockBody(stripped, ":root");
  if (!rootBody) return [];
  const declared = [
    ...new Set([...rootBody.matchAll(/(--[a-z][a-z0-9-]*)\s*:/g)].map((m) => m[1] ?? "")),
  ].filter(Boolean);
  // 去掉声明区（仅检查 CSS 其余消费区的 var(--x) 与生产源码字符串中的完整 CSS 变量名 --x，排除 src/dev/）
  const prodLiterals = [...files.entries()]
    .filter(([file]) => isProductionSrcPath(file) && !file.startsWith("src/dev/"))
    .flatMap(([file, content]) => collectStringLiteralsFromTsAst(file, content))
    .join("\n");
  return declared
    .filter(
      (varName) =>
        !stripped.includes(`var(${varName})`) && !hasExactCssVarRef(prodLiterals, varName),
    )
    .sort();
}

function themeTokenUsedInTokens(tokenVar: string, cssStripped: string, tokens: readonly string[]): boolean {
  if (cssStripped.includes(`var(${tokenVar})`)) return true;
  const m = /^--(color|shadow|radius|text|ease|animate|font)-(.+)$/.exec(tokenVar);
  if (!m) return true;
  const [, ns, name] = m;
  if (!name) return true;

  for (const raw of tokens) {
    if (hasExactCssVarRef(raw, tokenVar)) return true;
    const segs = raw.replace(/^!|!$/g, "").split(":");
    const utility = (segs[segs.length - 1] ?? "").replace(/^[!-]/, "");
    const base = utility.split("/")[0] ?? "";
    if (ns === "color") {
      if (
        new RegExp(
          `^(?:bg|text|border|border-[xytblrse]|divide|outline|ring|ring-offset|inset-ring|shadow|fill|stroke|decoration|accent|caret|placeholder)-${name}$`,
        ).test(base)
      ) {
        return true;
      }
    } else if (ns === "shadow" && base === `shadow-${name}`) {
      return true;
    } else if (ns === "radius" && new RegExp(`^rounded(?:-[a-z]{1,2})?-${name}$`).test(base)) {
      return true;
    } else if (ns === "text" && base === `text-${name}`) {
      return true;
    } else if (ns === "ease" && base === `ease-${name}`) {
      return true;
    } else if (ns === "animate" && base === `animate-${name}`) {
      return true;
    } else if (ns === "font" && base === `font-${name}`) {
      return true;
    }
  }
  return false;
}

function findUnusedThemeTokens(cssSrc: string, files: ReadonlyMap<string, string>): string[] {
  const stripped = stripCssComments(cssSrc);
  const themeBody = extractCssBlockBody(stripped, "@theme");
  if (!themeBody) return [];
  const flatTheme = themeBody.replace(/\{[^{}]*\}/g, "");
  const tokens = [...flatTheme.matchAll(/(--[a-z][a-z0-9-]*)\s*:\s*([^;]+);/g)]
    .filter(([, name, val]) => Boolean(name) && val?.trim() !== "initial" && !/^--text-[a-z-]+--/.test(name ?? ""))
    .map(([, name]) => name ?? "");

  // 排除开发样板页（src/dev），确保业务代码真实消费声明的语义 Token。
  const prodTokens: string[] = [];
  for (const [file, content] of files) {
    if (!isProductionSrcPath(file)) continue;
    if (file.startsWith("src/dev/")) continue;
    for (const lit of collectStringLiteralsFromTsAst(file, content)) {
      for (const tok of lit.split(/\s+/)) {
        if (tok) prodTokens.push(tok);
      }
    }
  }
  return [...new Set(tokens)]
    .filter((tok) => !themeTokenUsedInTokens(tok, stripped, prodTokens))
    .sort();
}

describe("src/styles.css 死 @utility 与死 CSS Token 守卫（H-045）", () => {
  it("负向与边界样例：免疫正则/模板注释/JSX 撇号/测试目录，拦截死 @utility、孤儿 :root 变量与未消费 @theme Token", () => {
    const css = [
      "@theme {",
      "  --color-used: var(--used);",
      "  --color-dead-token: var(--dead-token);",
      "  --text-ui: 13px;",
      "  --text-ui--line-height: 1.4;",
      "}",
      ":root {",
      "  --used: #111111;",
      "  --dead-token: #222222;",
      "  --orphan-root-var: #333333;",
      "  --foo: #444444;",
      "}",
      "@utility used-util { color: red; }",
      "@utility dead-util { color: blue; }",
      "@utility card { display: block; }",
      "@utility tab-* { tab-size: 4; }",
      "@utility unused-fn-* { opacity: 1; }",
      "/* @utility commented-out { color: green; } */",
    ].join("\n");

    const files = new Map<string, string>([
      [
        "src/lib/ui/select.tsx",
        [
          'export const clean = (s: string) => s.replace(/["\\\\]/g, "\\\\$&");',
          "// dead-util 紧跟含双引号的正则后仍应被剥离",
          'export const r2 = /[/*]/;',
          'export const prefixCollision = "--foo-bar";',
          'export const C = ({ card }: { card: boolean }) => {',
          '  const cls = `${card ? "hover:used-util tab-4 bg-used text-ui" : /* dead-util */ ""} ${card ? "a`b" : ""}`;',
          "  // dead-util 紧跟含反引号字符串的模板后仍应被剥离",
          "  return <p className={cls}>User's guide{/* dead-util */}</p>;",
          "};",
        ].join("\n"),
      ],
      // 样板页与测试文件中的引用均不计入生产 CSS Token / @utility / :root 变量消费
      [
        "src/dev/design-specimen/Scales.tsx",
        'export const s = "bg-dead-token dead-util --orphan-root-var";\n',
      ],
      ["src/app/tests/fixture.ts", 'export const f = "dead-util card unused-fn-1 bg-dead-token";\n'],
      ["src/app/App.test.tsx", 'export const t = "dead-util card";\n'],
    ]);

    expect(findUnusedCssUtilities(css, files)).toEqual(["card", "dead-util", "unused-fn-*"]);
    expect(findOrphanRootVariables(css, files)).toEqual(["--foo", "--orphan-root-var"]);
    expect(findUnusedThemeTokens(css, files)).toEqual(["--color-dead-token"]);
  });

  it("真仓断言：src/styles.css 及子样式零死 @utility、零孤儿 :root 变量、无孤儿子模块且未消费 @theme Token 仅限 arch-baseline.json 存量", () => {
    const partialEntries = Object.entries(STYLE_PARTIAL_SOURCES).sort(([a], [b]) => a.localeCompare(b));
    expect(partialEntries.length).toBeGreaterThanOrEqual(3);
    for (const [rawPath, content] of partialEntries) {
      expect(content.trim().length, `${rawPath} 源码不应为空`).toBeGreaterThan(0);
      const relImport = `./styles/${rawPath.slice("/src/styles/".length)}`;
      expect(STYLES_SOURCE, `src/styles.css 未导入子样式 ${relImport}`).toContain(`@import "${relImport}";`);
    }

    const prodFiles = readProductionSrcFiles();
    expect(findUnusedCssUtilities(ALL_STYLES_SOURCE, prodFiles)).toEqual([]);
    expect(findOrphanRootVariables(ALL_STYLES_SOURCE, prodFiles)).toEqual([]);

    const unusedTheme = findUnusedThemeTokens(ALL_STYLES_SOURCE, prodFiles);
    const allowedTokens = new Set<string>(BASELINE.unused_css_tokens ?? []);
    expect(
      unusedTheme.filter((t) => !allowedTokens.has(t)),
      "src/styles.css @theme 中新增了业务源码未消费的死 Token（H-045）",
    ).toEqual([]);
    const unusedSet = new Set(unusedTheme);
    expect(
      [...allowedTokens].filter((t) => !unusedSet.has(t)),
      "harness/arch-baseline.json#unused_css_tokens 中存在已被消费或删除的 Token，请同步移除",
    ).toEqual([]);
  });
});

// ---- 前端单测条件注册 AST 守卫（随 node-guards 在 frontend 域必跑，防止仅改 src/**/*.test.* 时绕过） ----

describe("前端单测 AST 守卫：禁止条件注册跳过用例", () => {
  it("负向与正向样例：拦截 if/短路/三元/白名单误用，放行测试体内常规 if", () => {
    expect(
      findDisallowedConditionalTests("src/a.test.ts", 'if (false) { it("x", () => {}); }').length,
    ).toBe(1);
    expect(
      findDisallowedConditionalTests(
        "src/a.test.ts",
        'if (shouldRunFunctionalScheme("light")) { it("x", () => {}); }',
      ).length,
    ).toBe(1);
    expect(
      findDisallowedConditionalTests("src/a.test.tsx", 'flag && test("x", () => {});').length,
    ).toBe(1);
    expect(
      findDisallowedConditionalTests(
        "src/ok.test.ts",
        'describe("d", () => { it("ok", () => { if (flag) { expect(1).toBe(1); } }); });',
      ),
    ).toEqual([]);
  });

  it("真仓断言：src/ 全部单测文件均无条件注册跳过用例", () => {
    const entries = Object.entries(SRC_UNIT_TEST_SOURCES);
    expect(entries.length).toBeGreaterThan(20);
    const violations: string[] = [];
    for (const [rawPath, content] of entries.sort(([a], [b]) => a.localeCompare(b))) {
      violations.push(...findDisallowedConditionalTests(rawPath.replace(/^\//, ""), content));
    }
    expect(violations).toEqual([]);
  });
});
