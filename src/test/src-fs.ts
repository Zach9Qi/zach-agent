// 供 node-guards 守卫单测快速读取仓库 src/ 源码原文：
// 直接复用 TypeScript 自带的 ts.sys（无需在前端 tsconfig.json 引入 node 类型），
// 避免在三个守卫单测里各自展开数百个 Vite `?raw` 虚拟模块导致 Vitest 启动/转换耗时膨胀。
import ts from "typescript";

export const SRC_MODULE_EXTS = [".ts", ".tsx", ".mts", ".cts", ".js", ".jsx", ".mjs", ".cjs"] as const;

function toRepoRelPosix(filePath: string): string {
  const norm = filePath.replaceAll("\\", "/");
  const cwd = ts.sys.getCurrentDirectory().replaceAll("\\", "/").replace(/\/$/, "");
  if (norm.startsWith(`${cwd}/`)) {
    return norm.slice(cwd.length + 1);
  }
  return norm.replace(/^\.\//, "").replace(/^\//, "");
}

export function readFilesInDirByExts(
  dir: string,
  exts: readonly string[],
  filter?: (relPath: string) => boolean,
): Map<string, string> {
  const paths = ts.sys.readDirectory(dir, exts).map(toRepoRelPosix).sort();
  const files = new Map<string, string>();
  for (const rel of paths) {
    if (filter && !filter(rel)) continue;
    const content = ts.sys.readFile(rel, "utf8");
    if (content === undefined) {
      throw new Error(`无法读取源文件：${rel}`);
    }
    files.set(rel, content);
  }
  return files;
}

export function readRepoTextFile(relPath: string): string {
  const content = ts.sys.readFile(relPath, "utf8");
  if (content === undefined) {
    throw new Error(`无法读取仓库文件：${relPath}`);
  }
  return content;
}

function readFilesByExts(exts: readonly string[], filter?: (relPath: string) => boolean): Map<string, string> {
  return readFilesInDirByExts("src", exts, filter);
}

export function isProductionSrcFile(relPath: string): boolean {
  const norm = relPath.replaceAll("\\", "/").replace(/^\//, "");
  if (!norm.startsWith("src/")) return false;
  if (norm.startsWith("src/test/") || norm.includes("/tests/")) return false;
  const base = norm.slice(norm.lastIndexOf("/") + 1);
  return !base.includes(".test.") && !base.includes(".spec.");
}

export function readProductionSrcFiles(): Map<string, string> {
  return readFilesByExts(SRC_MODULE_EXTS, isProductionSrcFile);
}

export function readSrcUnitTestFiles(): Map<string, string> {
  return readFilesByExts([".ts", ".tsx"], (rel) => rel.endsWith(".test.ts") || rel.endsWith(".test.tsx"));
}

export function readTauriSmokeTestFiles(): Map<string, string> {
  return readFilesInDirByExts("e2e-tauri", [".ts"], (rel) => rel.endsWith(".test.ts"));
}

export function readE2eSpecFiles(): Map<string, string> {
  return readFilesInDirByExts("e2e", [".ts"], (rel) => rel.endsWith(".spec.ts"));
}

export function readAllSrcTsFiles(): Map<string, string> {
  return readFilesByExts([".ts", ".tsx"]);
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

/** 按 `@/` 别名或相对路径，并按 `SRC_MODULE_EXTS` 与 `/index.*` 解析仓内本地模块路径。 */
export function resolveLocalModule(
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
  for (const ext of SRC_MODULE_EXTS) {
    if (knownFiles.has(`${base}${ext}`)) return `${base}${ext}`;
  }
  for (const ext of SRC_MODULE_EXTS) {
    if (knownFiles.has(`${base}/index${ext}`)) return `${base}/index${ext}`;
  }
  return null;
}
