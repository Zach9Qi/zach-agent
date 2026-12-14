// @vitest-environment node
import { describe, expect, it } from "vitest";

import {
  buildSaveTemplateInput,
  buildTemplatePreviewText,
  createEditTemplateDraft,
  createTemplateDraft,
  generateTemplateSlug,
} from "./template-skill-draft";

describe("template-skill-draft 校验与单遍预览纯函数", () => {
  it("拒绝保留斜杠命令 compact/skill、非法 ID、空标题/空正文及重复或非法参数名", () => {
    expect(generateTemplateSlug("compact", [])).toBe("compact-2");
    expect(generateTemplateSlug("skill", [])).toBe("skill-2");

    const base = createTemplateDraft([]);
    expect(buildSaveTemplateInput({ ...base, id: "compact", title: "测试", body: "hi" }, true, [])).toEqual({
      ok: false,
      message: "模板 ID「compact」与系统保留斜杠命令冲突，请使用其他 ID",
    });
    expect(buildSaveTemplateInput({ ...base, id: "skill", title: "测试", body: "hi" }, true, [])).toEqual({
      ok: false,
      message: "模板 ID「skill」与系统保留斜杠命令冲突，请使用其他 ID",
    });
    expect(buildSaveTemplateInput({ ...base, id: "Bad_ID", title: "测试", body: "hi" }, true, [])).toEqual({
      ok: false,
      message: "ID 须以小写字母或数字开头，仅含小写字母、数字、连字符或下划线",
    });
    expect(buildSaveTemplateInput({ ...base, id: "review", title: "  ", body: "hi" }, true, [])).toEqual({
      ok: false,
      message: "请输入模板标题",
    });
    expect(buildSaveTemplateInput({ ...base, id: "review", title: "审查", body: " \n " }, true, [])).toEqual({
      ok: false,
      message: "请输入模板正文内容",
    });
    expect(buildSaveTemplateInput({ ...base, id: "review", title: "审查", body: "ok" }, true, ["review"])).toEqual({
      ok: false,
      message: "模板 ID「review」已存在，请更换标识",
    });
    expect(
      buildSaveTemplateInput(
        {
          ...base,
          id: "review",
          title: "审查",
          body: "Check {{scope}}",
          args: [
            { key: "1", name: "scope", label: "", description: "", defaultValue: "", required: true },
            { key: "2", name: "scope", label: "", description: "", defaultValue: "", required: false },
          ],
        },
        true,
        [],
      ),
    ).toEqual({
      ok: false,
      message: "参数变量名「scope」重复，请修改",
    });

    const valid = buildSaveTemplateInput(
      {
        ...base,
        id: "review",
        title: "代码审查",
        description: "聚焦安全性",
        args: [
          { key: "1", name: "scope", label: "范围", description: "", defaultValue: "src/", required: true },
        ],
        body: "Review {{scope}}: {{input}}",
      },
      true,
      [],
    );
    expect(valid).toEqual({
      ok: true,
      input: {
        kind: "template",
        id: "review",
        title: "代码审查",
        description: "聚焦安全性",
        args: [{ name: "scope", label: "范围", defaultValue: "src/", required: true }],
        body: "Review {{scope}}: {{input}}",
      },
    });
  });

  it("buildTemplatePreviewText 执行严格单遍展开且支持默认值回退不二次解析输入值", () => {
    const draft = createEditTemplateDraft({
      id: "audit",
      title: "审计",
      description: "",
      scope: "global",
      readonly: false,
      sourcePath: "templates/audit.md",
      args: [{ name: "scope", defaultValue: "crates/", required: true }],
      body: "[{{date}}] {{scope}} -> {{input}}",
    });

    // {{input}} 中包含 {{scope}} 字面量不得被二次替换
    const preview = buildTemplatePreviewText(
      draft.body,
      draft.args,
      "检查 {{scope}} 边界",
      {},
      "2026-12-14",
    );
    expect(preview).toBe("[2026-12-14] crates/ -> 检查 {{scope}} 边界");

    const overridden = buildTemplatePreviewText(
      draft.body,
      draft.args,
      "diff",
      { scope: "src/services" },
      "2026-12-14",
    );
    expect(overridden).toBe("[2026-12-14] src/services -> diff");
  });
});
