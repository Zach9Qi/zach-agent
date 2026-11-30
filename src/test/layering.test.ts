// @vitest-environment node
// 分层规则的结构测试：用真实的 eslint.config.js 去 lint 故意违规的代码片段，
// 断言规则拦得住、报错里带修复方法。只看 `bun run lint` 通过证明不了规则存在，
// 规则被误删或写错时现有代码照样是绿的。
import { ESLint } from "eslint";
import { beforeAll, describe, expect, it } from "vitest";

const LAYER_RULE = "boundaries/dependencies";
const UNKNOWN_FILE_RULE = "boundaries/no-unknown-files";

let eslint: ESLint;

beforeAll(() => {
  // cwd 由 vitest 设为仓库根目录，eslint.config.js 和 tsconfig.json 都从这里解析。
  eslint = new ESLint();
});

// filePath 只决定被 lint 的文件属于哪一层，文件本身不需要存在；
// 被 import 的目标必须是真实文件，否则解析器认不出它属于哪一层。
async function lint(filePath: string, code: string) {
  const [result] = await eslint.lintText(code, { filePath });
  if (!result) throw new Error(`ESLint 没有返回 ${filePath} 的结果`);
  return result.messages;
}

async function layerErrors(filePath: string, code: string) {
  const messages = await lint(filePath, code);
  return messages.filter((m) => m.ruleId === LAYER_RULE).map((m) => m.message);
}

describe("前端分层：违规必须被拦截并给出修复方法", () => {
  it("features 之间用别名互相 import", async () => {
    const errors = await layerErrors(
      "src/features/app-info/Sample.ts",
      'export { TitleBar } from "@/features/window-chrome/TitleBar";\n',
    );
    expect(errors).toHaveLength(1);
    expect(errors[0]).toContain("features 之间不能互相依赖，把共享逻辑移到 services 或 lib");
  });

  it("features 之间用相对路径互相 import", async () => {
    const errors = await layerErrors(
      "src/features/app-info/Sample.ts",
      'import { TitleBar } from "../window-chrome/TitleBar";\nexport const C = TitleBar;\n',
    );
    expect(errors).toHaveLength(1);
    expect(errors[0]).toContain("features 之间不能互相依赖");
  });

  it("feature 反向依赖 app", async () => {
    const errors = await layerErrors(
      "src/features/app-info/Sample.ts",
      'import { App } from "@/app/App";\nexport const C = App;\n',
    );
    expect(errors).toHaveLength(1);
    expect(errors[0]).toContain("features 不能依赖 app");
  });

  it("services 反向依赖 features", async () => {
    const errors = await layerErrors(
      "src/services/sample.ts",
      'import { AppInfoPanel } from "@/features/app-info/AppInfoPanel";\nexport const C = AppInfoPanel;\n',
    );
    expect(errors).toHaveLength(1);
    expect(errors[0]).toContain("services 不能依赖 features 或 app");
  });

  it("lib 反向依赖 services", async () => {
    const errors = await layerErrors(
      "src/lib/sample.ts",
      'import { fetchAppInfo } from "@/services/app-info";\nexport const f = fetchAppInfo;\n',
    );
    expect(errors).toHaveLength(1);
    expect(errors[0]).toContain("lib 只能依赖 types");
  });

  it("types 依赖 lib", async () => {
    const errors = await layerErrors(
      "src/types/sample.ts",
      'import { cn } from "@/lib/cn";\nexport const f = cn;\n',
    );
    expect(errors).toHaveLength(1);
    expect(errors[0]).toContain("types 是最底层");
  });

  it("feature 直接调用 Tauri IPC（静态 import）", async () => {
    const errors = await layerErrors(
      "src/features/app-info/Sample.ts",
      'import { invoke } from "@tauri-apps/api/core";\nexport const f = invoke;\n',
    );
    expect(errors).toHaveLength(1);
    expect(errors[0]).toContain("只有 services 能调用 Tauri IPC");
  });

  it("feature 直接调用 Tauri IPC（动态 import）", async () => {
    const errors = await layerErrors(
      "src/features/app-info/Sample.ts",
      'export const load = () => import("@tauri-apps/api/window");\n',
    );
    expect(errors).toHaveLength(1);
    expect(errors[0]).toContain("只有 services 能调用 Tauri IPC");
  });

  it("app 和 lib 也不能直接调用 Tauri IPC", async () => {
    const code = 'import { listen } from "@tauri-apps/api/event";\nexport const f = listen;\n';
    expect(await layerErrors("src/app/Sample.ts", code)).toHaveLength(1);
    expect(await layerErrors("src/lib/sample.ts", code)).toHaveLength(1);
  });

  // 审查 T-002 首轮：规则只匹配 .ts/.tsx 时，其他脚本扩展名可以整个绕过分层检查。
  it.each(["mts", "cts", "js", "jsx", "mjs", "cjs"])(
    "%s 文件同样受分层与 Tauri IPC 约束",
    async (ext) => {
      // .cjs 按 CommonJS 解析，import 语句是语法错误，真实写法是 require。
      const code =
        ext === "cjs"
          ? [
              'const { TitleBar } = require("@/features/window-chrome/TitleBar");',
              'const { invoke } = require("@tauri-apps/api/core");',
              "module.exports = [TitleBar, invoke];",
            ]
          : [
              'import { TitleBar } from "@/features/window-chrome/TitleBar";',
              'import { invoke } from "@tauri-apps/api/core";',
              "export const parts = [TitleBar, invoke];",
            ];
      const errors = await layerErrors(`src/features/app-info/sample.${ext}`, code.join("\n") + "\n");
      expect(errors).toHaveLength(2);
      expect(errors[0]).toContain("features 之间不能互相依赖");
      expect(errors[1]).toContain("只有 services 能调用 Tauri IPC");
    },
  );

  it("入口 main.tsx 越过 app 直接依赖其他层时，报错信息完整", async () => {
    const errors = await layerErrors(
      "src/main.tsx",
      [
        'import { fetchAppInfo } from "@/services/app-info";',
        'import { invoke } from "@tauri-apps/api/core";',
        "export const parts = [fetchAppInfo, invoke];",
        "",
      ].join("\n"),
    );
    expect(errors).toHaveLength(2);
    expect(errors[0]).toContain("src/main.tsx 只负责挂载 src/app");
    expect(errors[1]).toContain("只有 services 能调用 Tauri IPC");
    // 模板变量取不到值时会留下空主语或双空格，这里一并锁住。
    for (const message of errors) {
      expect(message).not.toMatch(/^\s|\s{2}/);
    }
  });

  it("src 下不属于任何一层的文件被拦截", async () => {
    const messages = await lint("src/utils/sample.ts", "export const x = 1;\n");
    // no-unknown-files 不支持自定义信息，修复方法写在 eslint.config.js 该规则的注释里。
    expect(messages.filter((m) => m.ruleId === UNKNOWN_FILE_RULE)).toHaveLength(1);
  });
});

describe("前端分层：合法依赖不被误伤", () => {
  it("feature 依赖 services、lib、types 与第三方库", async () => {
    const messages = await lint(
      "src/features/app-info/Sample.ts",
      [
        'import { useState } from "react";',
        'import { fetchAppInfo } from "@/services/app-info";',
        'import { cn } from "@/lib/cn";',
        'import type { AppInfo } from "@/types/app-info";',
        "export const parts: [typeof useState, typeof fetchAppInfo, typeof cn] = [useState, fetchAppInfo, cn];",
        "export type Info = AppInfo;",
        "",
      ].join("\n"),
    );
    expect(messages).toEqual([]);
  });

  it("同一 feature 内部用相对路径互相 import", async () => {
    expect(
      await layerErrors(
        "src/features/app-info/Sample.ts",
        'export { AppInfoPanel } from "./AppInfoPanel";\n',
      ),
    ).toEqual([]);
  });

  it("services 调用 Tauri IPC", async () => {
    expect(
      await layerErrors(
        "src/services/sample.ts",
        'import { invoke } from "@tauri-apps/api/core";\nexport const f = invoke;\n',
      ),
    ).toEqual([]);
  });

  it("app 组装多个 feature", async () => {
    expect(
      await layerErrors(
        "src/app/Sample.ts",
        [
          'import { AppInfoPanel } from "@/features/app-info/AppInfoPanel";',
          'import { TitleBar } from "@/features/window-chrome/TitleBar";',
          "export const parts = [AppInfoPanel, TitleBar];",
          "",
        ].join("\n"),
      ),
    ).toEqual([]);
  });
});
