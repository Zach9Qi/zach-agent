/** 并行执行全部 4 个 tsconfig 的 --noEmit 类型检查，压降本地与 CI typecheck 耗时。 */
import { spawn } from "node:child_process";
import { existsSync } from "node:fs";
import { dirname, resolve } from "node:path";
import { fileURLToPath } from "node:url";

const REPO_ROOT = resolve(dirname(fileURLToPath(import.meta.url)), "..");
const PROJECTS = [
  "tsconfig.json",
  "tsconfig.node.json",
  "tsconfig.e2e.json",
  "tsconfig.tauri-e2e.json",
] as const;

function resolveTscBin(): string {
  const candidates =
    process.platform === "win32"
      ? ["tsc.exe", "tsc.cmd", "tsc"]
      : ["tsc"];
  for (const name of candidates) {
    const abs = resolve(REPO_ROOT, "node_modules", ".bin", name);
    if (existsSync(abs)) {
      return abs;
    }
  }
  return "tsc";
}

function runProject(tscBin: string, project: string): Promise<{ project: string; code: number; output: string }> {
  return new Promise((resolvePromise) => {
    const child = spawn(tscBin, ["-p", project, "--noEmit"], {
      cwd: REPO_ROOT,
      stdio: ["ignore", "pipe", "pipe"],
    });
    const chunks: string[] = [];
    child.stdout.on("data", (buf: Buffer) => chunks.push(buf.toString("utf-8")));
    child.stderr.on("data", (buf: Buffer) => chunks.push(buf.toString("utf-8")));
    child.on("error", (err) => {
      resolvePromise({ project, code: 1, output: String(err) });
    });
    child.on("close", (code) => {
      resolvePromise({ project, code: code ?? 1, output: chunks.join("") });
    });
  });
}

async function main(): Promise<void> {
  const tscBin = resolveTscBin();
  const results = await Promise.all(PROJECTS.map((project) => runProject(tscBin, project)));
  let failed = false;
  for (const res of results) {
    if (res.code !== 0) {
      failed = true;
      process.stderr.write(`[typecheck] FAIL ${res.project}\n${res.output}\n`);
    }
  }
  if (failed) {
    process.exitCode = 1;
  }
}

await main();
