// @vitest-environment node
import { describe, expect, it } from "vitest";

// 7 个官方服务商域名字面量（唯一真相源仅允许存在于宿主 Rust provider_presets.rs 与服务商预设测试夹具 JSON）。
const FORBIDDEN_PROVIDER_DOMAINS = [
  "api.anthropic.com",
  "api.openai.com",
  "deepseek.com",
  "openrouter.ai",
  "moonshot.cn",
  "bigmodel.cn",
  "aliyuncs.com",
] as const;

// 与 src/test/layering.test.ts 一致，通过 Vite ?raw glob 读取真实源码，避免前端 tsconfig 引入 node 类型。
const SCANNED_SOURCES = import.meta.glob<string>(
  ["/src/**/*.{ts,tsx}", "!/src/**/*.test.*", "/e2e/tauri-mock.ts"],
  { query: "?raw", import: "default", eager: true },
);

interface DomainViolation {
  file: string;
  line: number;
  domain: string;
}

function scanTextForProviderDomains(file: string, content: string): DomainViolation[] {
  const violations: DomainViolation[] = [];
  const lines = content.split(/\r?\n/);
  for (let index = 0; index < lines.length; index += 1) {
    const lower = (lines[index] ?? "").toLowerCase();
    for (const domain of FORBIDDEN_PROVIDER_DOMAINS) {
      if (lower.includes(domain)) {
        violations.push({ file, line: index + 1, domain });
      }
    }
  }
  return violations;
}

describe("前端服务商预设单一真相源域名扫描守卫（ADR-0021 第 2 节）", () => {
  it("扫描器对违规样例准确拦截并对中性示例域名放行", () => {
    const bad = scanTextForProviderDomains(
      "sample.ts",
      'const a = "https://API.OPENAI.COM/v1";\nconst b = "https://open.bigmodel.cn/api/paas";',
    );
    expect(bad).toEqual([
      { file: "sample.ts", line: 1, domain: "api.openai.com" },
      { file: "sample.ts", line: 2, domain: "bigmodel.cn" },
    ]);

    const ok = scanTextForProviderDomains(
      "sample.ts",
      'const placeholder = "https://api.example.com";\nconst relay = "https://gateway.internal";',
    );
    expect(ok).toEqual([]);
  });

  it("src/**/*.{ts,tsx}（排除 *.test.*）与 e2e/tauri-mock.ts 均不得出现 7 个服务商域名字面量", () => {
    const entries = Object.entries(SCANNED_SOURCES);
    expect(entries.length).toBeGreaterThan(10);
    expect(SCANNED_SOURCES["/e2e/tauri-mock.ts"]).toBeDefined();
    expect(SCANNED_SOURCES["/src/features/settings/provider-profile-draft.ts"]).toBeDefined();

    const violations: DomainViolation[] = [];
    for (const [file, content] of entries) {
      const relative = file.replace(/^\/+/, "");
      violations.push(...scanTextForProviderDomains(relative, content));
    }

    expect(violations).toEqual([]);
  });
});
