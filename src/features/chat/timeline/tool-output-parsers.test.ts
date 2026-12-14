// @vitest-environment node
import { describe, expect, it } from "vitest";

import {
  extractReadImage,
  parseGrepOutput,
  parseReadTextOutput,
  parseSkillBoundedTextOutput,
  parseSkillLoadDisplayMeta,
  parseSkillResourceDisplayMeta,
  parseTerminalsOutput,
} from "./tool-output-parsers";

describe("tool-output-parsers 工具出参解析", () => {
  it("parseReadTextOutput 剥离行号与分页尾部，格式不符或空文件正确分类", () => {
    expect(parseReadTextOutput("")).toEqual({ kind: "empty" });
    expect(parseReadTextOutput("[empty file]")).toEqual({ kind: "empty" });
    expect(parseReadTextOutput("failed to open file foo.rs")).toEqual({
      kind: "raw",
      text: "failed to open file foo.rs",
    });

    const parsed = parseReadTextOutput(
      " 10| fn main() {}\n 11|   // end\n[truncated: showing lines 10-11 of 200; use offset=12 to continue]",
    );
    expect(parsed).toEqual({
      kind: "code",
      code: "fn main() {}\n  // end",
      lineNumbers: [10, 11],
      startLine: 10,
      endLine: 11,
      truncatedNotice: "[truncated: showing lines 10-11 of 200; use offset=12 to continue]",
    });
  });

  it("extractReadImage 仅提取安全光栅引用元数据，拒绝错误状态、零宽高与 SVG", () => {
    const shaA = "a".repeat(64);
    const shaB = "b".repeat(64);
    expect(
      extractReadImage({
        isError: false,
        content: [
          { type: "text", text: "[image chart.png 800x600 2048B]" },
          {
            type: "image_ref",
            imageRef: {
              sha256: shaA,
              mediaType: "image/png",
              width: 800,
              height: 600,
              byteSize: 2048,
            },
          },
        ],
      }),
    ).toEqual({
      sha256: shaA,
      mediaType: "image/png",
      width: 800,
      height: 600,
      byteSize: 2048,
      summaryText: "[image chart.png 800x600 2048B]",
    });

    expect(
      extractReadImage({
        isError: false,
        content: [
          {
            type: "image_ref",
            imageRef: {
              sha256: shaB,
              mediaType: "image/webp",
              width: 320,
              height: 240,
              byteSize: 4096,
            },
          },
        ],
      }),
    ).toEqual({
      sha256: shaB,
      mediaType: "image/webp",
      width: 320,
      height: 240,
      byteSize: 4096,
    });

    expect(
      extractReadImage({
        isError: false,
        content: [
          {
            type: "image_ref",
            imageRef: {
              sha256: shaA,
              mediaType: "image/svg+xml",
              width: 100,
              height: 100,
              byteSize: 10,
            },
          },
        ],
      }),
    ).toBeNull();

    expect(
      extractReadImage({
        isError: false,
        content: [
          {
            type: "image_ref",
            imageRef: {
              sha256: shaA,
              mediaType: "image/png",
              width: 0,
              height: 10,
              byteSize: 10,
            },
          },
        ],
      }),
    ).toBeNull();
  });

  it("parseGrepOutput 区分 content / count / files / no matches 并剥离截断提示", () => {
    expect(parseGrepOutput("[no matches]")).toEqual({ kind: "empty" });
    expect(
      parseGrepOutput(
        "docs/specs/T-096-syntax-highlight-and-responsive-diff.md-10-before\n" +
          "docs/specs/T-096-syntax-highlight-and-responsive-diff.md:11:const hit = 1;\n" +
          "src/a.ts:12:let x = 1;\nsrc/a.ts-13-let y = 2;\n--\nsrc/b.ts:5:x();\n" +
          "[truncated: showing 3 matches; refine pattern/glob or use offset read]",
      ),
    ).toEqual({
      kind: "content",
      groups: [
        {
          filePath: "docs/specs/T-096-syntax-highlight-and-responsive-diff.md",
          entries: [
            { lineNo: 10, text: "before", isContext: true },
            { lineNo: 11, text: "const hit = 1;", isContext: false },
          ],
        },
        {
          filePath: "src/a.ts",
          entries: [
            { lineNo: 12, text: "let x = 1;", isContext: false },
            { lineNo: 13, text: "let y = 2;", isContext: true },
          ],
        },
        {
          filePath: "src/b.ts",
          entries: [{ lineNo: 5, text: "x();", isContext: false }],
        },
      ],
      truncatedNotice: "[truncated: showing 3 matches; refine pattern/glob or use offset read]",
    });
    expect(parseGrepOutput("parameter `pattern` cannot be empty")).toEqual({
      kind: "raw",
      text: "parameter `pattern` cannot be empty",
    });
    expect(parseGrepOutput("src/a.ts:4\nsrc/b.ts:1")).toEqual({
      kind: "count",
      items: [
        { filePath: "src/a.ts", count: 4 },
        { filePath: "src/b.ts", count: 1 },
      ],
    });
    expect(parseGrepOutput("src/a.ts\nsrc/b.ts")).toEqual({
      kind: "files",
      files: ["src/a.ts", "src/b.ts"],
    });
  });

  it("parseTerminalsOutput 解析终端列表与单终端详情", () => {
    expect(parseTerminalsOutput("[no open terminals]", false)).toEqual({ kind: "empty" });
    expect(
      parseTerminalsOutput("term_1 | PowerShell | idle | C:\\repo (awaiting_input)", false),
    ).toEqual({
      kind: "list",
      rows: [
        {
          terminalId: "term_1",
          shell: "PowerShell",
          state: "idle",
          cwd: "C:\\repo",
          flags: "awaiting_input",
        },
      ],
    });
    expect(
      parseTerminalsOutput("id=term_1 state=idle cwd=/repo\n---\nhello world", true),
    ).toEqual({
      kind: "detail",
      header: "id=term_1 state=idle cwd=/repo",
      body: "hello world",
    });
    expect(
      parseTerminalsOutput(
        "id=term_1 state=exited(0) cwd=/repo\n---\n[truncated: 4096B omitted]\ntail output",
        true,
      ),
    ).toEqual({
      kind: "detail",
      header: "id=term_1 state=exited(0) cwd=/repo",
      body: "tail output",
      truncatedNotice: "[truncated: 4096B omitted]",
    });
  });

  it("parseSkillLoadDisplayMeta / parseSkillResourceDisplayMeta / parseSkillBoundedTextOutput 安全解析元数据与截断提示", () => {
    expect(parseSkillLoadDisplayMeta(undefined)).toBeNull();
    expect(parseSkillLoadDisplayMeta("not-json")).toBeNull();
    expect(parseSkillLoadDisplayMeta("[REDACTED]")).toBeNull();
    expect(parseSkillLoadDisplayMeta(JSON.stringify({ truncated: true }))).toBeNull();

    expect(
      parseSkillLoadDisplayMeta(
        JSON.stringify({
          skillId: "pr-review",
          displayName: "PR 审查",
          source: "workspace",
          sourcePath: ".agents/skills/pr-review/SKILL.md",
          truncated: false,
        }),
      ),
    ).toEqual({
      skillId: "pr-review",
      displayName: "PR 审查",
      source: "workspace",
      sourcePath: ".agents/skills/pr-review/SKILL.md",
      truncated: false,
    });

    expect(
      parseSkillResourceDisplayMeta(
        JSON.stringify({
          skillId: "pr-review",
          displayName: "PR 审查",
          relativePath: "references/checklist.md",
          truncated: true,
        }),
      ),
    ).toEqual({
      skillId: "pr-review",
      displayName: "PR 审查",
      relativePath: "references/checklist.md",
      truncated: true,
    });

    expect(parseSkillBoundedTextOutput("# 技能指引\r\n正文")).toEqual({
      body: "# 技能指引\n正文",
    });
    expect(
      parseSkillBoundedTextOutput(
        "# 技能指引\r\n内容\r\n\r\n[truncated: SKILL.md exceeded 256 KiB read limit]",
      ),
    ).toEqual({
      body: "# 技能指引\n内容",
      truncatedNotice: "[truncated: SKILL.md exceeded 256 KiB read limit]",
    });
    expect(
      parseSkillBoundedTextOutput(
        "参考内容\n\n[truncated: skill resource exceeded 256 KiB read limit]",
      ),
    ).toEqual({
      body: "参考内容",
      truncatedNotice: "[truncated: skill resource exceeded 256 KiB read limit]",
    });
  });
});
