/** 内嵌模型目录生成脚本与 CLI 入口（聚合数据源、应用覆写并校验/写出确定性 JSON）。 */
import { existsSync, mkdirSync, readFileSync, writeFileSync } from "node:fs";
import { dirname, resolve } from "node:path";
import { fileURLToPath } from "node:url";

import {
  applyOverrides,
  DEFAULT_OVERRIDES_PATH,
  loadOverrides,
} from "./model-catalog-overrides";
import {
  CANONICAL_PROVIDER_PRIORITY,
  type CatalogModelSpec,
  type CatalogOverridesFile,
  type GeneratedCatalog,
  isBatchModelId,
  type ModelsDevProvider,
  type OpenRouterModel,
  PRESET_TO_MODELS_DEV,
  sortRecord,
} from "./model-catalog-schema";
import {
  convertModelsDevModel,
  convertOpenRouterModel,
  loadJsonSource,
  MODELS_DEV_URL,
  OPENROUTER_MODELS_URL,
} from "./model-catalog-sources";

export type { CatalogModelSpec };
export { applyOverrides, loadOverrides };

const SCRIPT_DIR = dirname(fileURLToPath(import.meta.url));
const REPO_ROOT = resolve(SCRIPT_DIR, "..");
const OUTPUT_PATH = resolve(
  REPO_ROOT,
  "crates",
  "runtime-config",
  "data",
  "model-catalog.generated.json",
);

interface CliOptions {
  checkOnly: boolean;
  skipOpenRouter: boolean;
  pretty: boolean;
  modelsDevInput?: string;
  openRouterInput?: string;
  overridesInput?: string;
  outputPath: string;
}

function parseCliArgs(argv: readonly string[]): CliOptions {
  const opts: CliOptions = {
    checkOnly: false,
    skipOpenRouter: false,
    pretty: false,
    outputPath: OUTPUT_PATH,
  };
  for (let i = 0; i < argv.length; i += 1) {
    const arg = argv[i];
    if (arg === "--check") {
      opts.checkOnly = true;
    } else if (arg === "--no-openrouter") {
      opts.skipOpenRouter = true;
    } else if (arg === "--pretty") {
      opts.pretty = true;
    } else if (arg === "--input-models-dev" && i + 1 < argv.length) {
      opts.modelsDevInput = argv[++i];
    } else if (arg === "--input-openrouter" && i + 1 < argv.length) {
      opts.openRouterInput = argv[++i];
    } else if (arg === "--overrides" && i + 1 < argv.length) {
      opts.overridesInput = argv[++i];
    } else if (arg === "--output" && i + 1 < argv.length) {
      opts.outputPath = resolve(argv[++i] ?? OUTPUT_PATH);
    } else {
      throw new Error(`未知参数：${arg}`);
    }
  }
  return opts;
}

export function buildCatalog(
  modelsDevRaw: Record<string, ModelsDevProvider>,
  openRouterModels: readonly OpenRouterModel[],
  overrides: CatalogOverridesFile,
): GeneratedCatalog {
  const presets: Record<string, Record<string, CatalogModelSpec>> = {};
  for (const [presetId, mdProviderId] of Object.entries(PRESET_TO_MODELS_DEV)) {
    const provider = modelsDevRaw[mdProviderId];
    const bucket: Record<string, CatalogModelSpec> = {};
    if (provider?.models) {
      for (const [rawId, model] of Object.entries(provider.models)) {
        const id = rawId.trim();
        if (!id || isBatchModelId(id)) continue;
        const converted = convertModelsDevModel(id, model);
        if (converted) bucket[id] = converted;
      }
    }
    if (presetId === "openrouter") {
      for (const orModel of openRouterModels) {
        const converted = convertOpenRouterModel(orModel);
        if (converted && !(converted[0] in bucket)) {
          bucket[converted[0]] = converted[1];
        }
      }
    }
    applyOverrides(bucket, overrides.presets?.[presetId], `presets.${presetId}`);
    presets[presetId] = sortRecord(bucket);
  }

  const canonical: Record<string, CatalogModelSpec> = {};
  for (const mdProviderId of CANONICAL_PROVIDER_PRIORITY) {
    const provider = modelsDevRaw[mdProviderId];
    if (!provider?.models) continue;
    for (const [rawId, model] of Object.entries(provider.models)) {
      const id = rawId.trim();
      const key = id.toLowerCase();
      // 跳过带厂商命名空间前缀或 :batch 异步批处理后缀的条目，确保 canonical 只由原生在线短名建索引。
      if (!key || key.includes("/") || isBatchModelId(key) || key in canonical) continue;
      const converted = convertModelsDevModel(id, model);
      if (converted) canonical[key] = converted;
    }
  }
  applyOverrides(canonical, overrides.canonical, "canonical");

  const sources = openRouterModels.length > 0 ? ["models.dev", "openrouter"] : ["models.dev"];
  return {
    schemaVersion: 1,
    sources,
    presets: sortRecord(presets),
    canonical: sortRecord(canonical),
  };
}

export async function runCli(argv: readonly string[]): Promise<number> {
  const opts = parseCliArgs(argv);
  const modelsDevData = (await loadJsonSource(
    MODELS_DEV_URL,
    opts.modelsDevInput,
  )) as Record<string, ModelsDevProvider>;

  let openRouterList: OpenRouterModel[] = [];
  if (!opts.skipOpenRouter) {
    const orPayload = (await loadJsonSource(
      OPENROUTER_MODELS_URL,
      opts.openRouterInput,
    )) as { data?: OpenRouterModel[] };
    openRouterList = Array.isArray(orPayload.data) ? orPayload.data : [];
  }

  const overridesPath = opts.overridesInput ? resolve(opts.overridesInput) : DEFAULT_OVERRIDES_PATH;
  const catalog = buildCatalog(modelsDevData, openRouterList, loadOverrides(overridesPath));
  const serialized = opts.pretty
    ? `${JSON.stringify(catalog, null, 2)}\n`
    : `${JSON.stringify(catalog)}\n`;

  if (opts.checkOnly) {
    if (!existsSync(opts.outputPath)) {
      process.stderr.write(
        `模型目录快照文件不存在（${opts.outputPath}），请先运行 bun run catalog:sync 生成。\n`,
      );
      return 1;
    }
    let existing: string;
    try {
      existing = readFileSync(opts.outputPath, "utf-8");
    } catch (err: unknown) {
      if (err instanceof Error && "code" in err && err.code === "ENOENT") {
        process.stderr.write(
          `模型目录快照文件不存在（${opts.outputPath}），请先运行 bun run catalog:sync 生成。\n`,
        );
        return 1;
      }
      throw err;
    }
    if (existing !== serialized) {
      process.stderr.write(
        `模型目录已过时，请运行 bun run catalog:sync 更新 ${opts.outputPath}\n`,
      );
      return 1;
    }
    process.stdout.write("模型目录校验一致。\n");
    return 0;
  }

  mkdirSync(dirname(opts.outputPath), { recursive: true });
  writeFileSync(opts.outputPath, serialized, "utf-8");

  const presetTotal = Object.values(catalog.presets).reduce(
    (sum, bucket) => sum + Object.keys(bucket).length,
    0,
  );
  const canonicalTotal = Object.keys(catalog.canonical).length;
  const bytes = Buffer.byteLength(serialized, "utf-8");
  process.stdout.write(
    `已生成 ${opts.outputPath}：presets=${presetTotal} 模型，canonical=${canonicalTotal} 模型，体积=${bytes} 字节。\n`,
  );
  return 0;
}

function isDirectEntry(): boolean {
  const entry = process.argv[1];
  if (!entry) return false;
  return resolve(entry) === fileURLToPath(import.meta.url);
}

if (isDirectEntry()) {
  runCli(process.argv.slice(2))
    .then((code) => {
      if (code !== 0) process.exitCode = code;
    })
    .catch((err: unknown) => {
      const msg = err instanceof Error ? err.message : String(err);
      process.stderr.write(`同步模型目录失败：${msg}\n`);
      process.exitCode = 1;
    });
}
