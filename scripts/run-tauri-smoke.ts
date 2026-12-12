import { spawnSync } from "node:child_process";
import fs from "node:fs";
import path from "node:path";
import { fileURLToPath } from "node:url";

const REPO_ROOT = path.resolve(path.dirname(fileURLToPath(import.meta.url)), "..");
const args = new Set(process.argv.slice(2));
const buildOnly = args.has("--build-only");
const skipBuild = args.has("--skip-build") || process.env.TAURI_SMOKE_SKIP_BUILD === "1";

function runStep(label: string, command: string, commandArgs: string[]): void {
  process.stdout.write(`\n[tauri-smoke] ${label}: ${command} ${commandArgs.join(" ")}\n`);
  const result = spawnSync(command, commandArgs, {
    cwd: REPO_ROOT,
    stdio: "inherit",
    shell: false,
  });
  if (result.error) {
    throw new Error(`${label} 启动失败：${result.error.message}`);
  }
  if (result.status !== 0) {
    process.exit(result.status ?? 1);
  }
}

function bunExecutable(): string {
  return process.platform === "win32" ? "bun.exe" : "bun";
}

function cargoExecutable(): string {
  return process.platform === "win32" ? "cargo.exe" : "cargo";
}

if (!skipBuild) {
  runStep("构建生产前端产物 dist/", bunExecutable(), ["run", "build"]);
  runStep("编译嵌入 dist/ 的真窗 e2e-harness 二进制", cargoExecutable(), [
    "build",
    "--manifest-path",
    "src-tauri/Cargo.toml",
    "--features",
    "tauri/custom-protocol,e2e-harness",
  ]);

  // 复制到独立目录与文件名，避免后续 `cargo test --workspace` / `tauri dev` 覆盖 `target/debug/zach-agent`，
  // 确保跳过构建重跑时绝不会误启动不含 `e2e-harness` 隔离保护的普通二进制。
  const ext = process.platform === "win32" ? ".exe" : "";
  const builtBinary = path.join(REPO_ROOT, "target", "debug", `zach-agent${ext}`);
  const isolatedDir = path.join(REPO_ROOT, "target", "tauri-smoke");
  const isolatedBinary = path.join(isolatedDir, `zach-agent-e2e${ext}`);
  fs.mkdirSync(isolatedDir, { recursive: true });
  fs.copyFileSync(builtBinary, isolatedBinary);
  process.stdout.write(`[tauri-smoke] 已输出隔离二进制：${isolatedBinary}\n`);
}

if (buildOnly) {
  process.exit(0);
}

runStep("运行真实 Tauri 窗口 Smoke 套件", bunExecutable(), [
  "x",
  "vitest",
  "run",
  "--config",
  "vitest.tauri-e2e.config.ts",
]);
