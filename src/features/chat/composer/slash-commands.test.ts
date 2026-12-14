// @vitest-environment node
import { describe, expect, it } from "vitest";

import type { SkillSummaryDto, TemplateSummaryDto } from "@/types/ipc-prompts";

import {
  filterSlashCommands,
  findExactSlashCommand,
  getSlashCommand,
  resolveSlashMenuNavigation,
  SLASH_COMMANDS,
  slashCommandOptionId,
  type SlashCommandContext,
} from "./slash-command-registry";
import {
  applyComposerTextChange,
  areComposerDraftsEqual,
  clearDraftCommand,
  draftForExplicitSkill,
  draftForTemplate,
  EMPTY_COMPOSER_DRAFT,
  extractSlashQuery,
  isUnknownSingleSegmentSlash,
  materializePlainSlashDraft,
  plainDraft,
  resolveComposerSubmission,
  updateDraftTemplateArg,
} from "./slash-commands";
import { buildSlashCommandMenu, slashMenuOptionId } from "./slash-menu-builder";
import { expandPromptTemplate, expandTemplateBody } from "@/shared/prompt-template";

const READY_CTX: SlashCommandContext = {
  isDesktop: true,
  hasMessages: true,
  isStreaming: false,
  isManualCompacting: false,
  sessionLoading: false,
  workspaceSaving: false,
  approvalModeSaving: false,
  rewindBusy: false,
};

describe("slash-commands 草稿辅助与命令注册表", () => {
  it("草稿构造与相等判断正确区分普通态与命令态", () => {
    expect(plainDraft("")).toBe(EMPTY_COMPOSER_DRAFT);
    expect(plainDraft("你好")).toEqual({ commandId: null, text: "你好" });
    expect(areComposerDraftsEqual(EMPTY_COMPOSER_DRAFT, { commandId: null, text: "" })).toBe(true);
    expect(
      areComposerDraftsEqual(
        { commandId: "compact", text: "保留接口" },
        { commandId: "compact", text: "保留接口" },
      ),
    ).toBe(true);
    expect(
      areComposerDraftsEqual(
        { commandId: "compact", text: "保留接口" },
        { commandId: null, text: "保留接口" },
      ),
    ).toBe(false);
    expect(SLASH_COMMANDS.map((item) => item.id)).toEqual(["compact"]);
    expect(getSlashCommand("compact").command).toBe("/compact");
    expect(slashCommandOptionId("menu-1", "compact")).toBe("menu-1-option-compact");
  });

  it("按命令名与中文用途大小写不敏感模糊过滤，未知词返回空列表", () => {
    expect(filterSlashCommands("", READY_CTX).map((item) => item.definition.id)).toEqual([
      "compact",
    ]);
    expect(filterSlashCommands("co", READY_CTX).map((item) => item.definition.id)).toEqual([
      "compact",
    ]);
    expect(filterSlashCommands("COMPACT", READY_CTX).map((item) => item.definition.id)).toEqual([
      "compact",
    ]);
    expect(filterSlashCommands("摘要", READY_CTX).map((item) => item.definition.id)).toEqual([
      "compact",
    ]);
    expect(filterSlashCommands("上下文", READY_CTX).map((item) => item.definition.id)).toEqual([
      "compact",
    ]);
    expect(filterSlashCommands("compcat", READY_CTX)).toEqual([]);
  });

  it.each<[string, Partial<SlashCommandContext>, boolean, string | undefined]>([
    ["就绪态", {}, true, undefined],
    ["非桌面预览", { isDesktop: false }, false, "仅桌面可用"],
    ["空对话", { hasMessages: false }, false, "暂无历史消息"],
    ["流式生成中", { isStreaming: true }, false, "正在生成"],
    ["手动压缩中", { isManualCompacting: true }, false, "正在压缩"],
    ["会话加载中", { sessionLoading: true }, false, "正在加载"],
    ["工作区保存中", { workspaceSaving: true }, false, "正在保存工作区"],
    ["权限模式切换中", { approvalModeSaving: true }, false, "正在切换权限"],
    ["回退执行中", { rewindBusy: true }, false, "正在回退"],
  ])("可用性评估（%s）返回准确 enabled 与原因", (_label, patch, enabled, reason) => {
    const [item] = filterSlashCommands("compact", { ...READY_CTX, ...patch });
    expect(item?.availability.enabled).toBe(enabled);
    expect(item?.disabled).toBe(!enabled);
    expect(item?.availability.disabledReason).toBe(reason);
  });
});

describe("extractSlashQuery 与路径/命令态隔离", () => {
  it("仅普通态单段 /[^\\s/]* 返回查询串，多段路径与命令态返回 null", () => {
    expect(extractSlashQuery(plainDraft("/"))).toBe("");
    expect(extractSlashQuery(plainDraft("/co"))).toBe("co");
    expect(extractSlashQuery(plainDraft("/COMPACT"))).toBe("COMPACT");
    expect(extractSlashQuery(plainDraft("/压缩"))).toBe("压缩");
    expect(extractSlashQuery(plainDraft("/compcat"))).toBe("compcat");

    expect(extractSlashQuery(EMPTY_COMPOSER_DRAFT)).toBeNull();
    expect(extractSlashQuery(plainDraft(" /compact"))).toBeNull();
    expect(extractSlashQuery(plainDraft("hello /compact"))).toBeNull();
    expect(extractSlashQuery(plainDraft("/usr/local/bin"))).toBeNull();
    expect(extractSlashQuery(plainDraft("/usr/"))).toBeNull();
    expect(extractSlashQuery(plainDraft("//comment"))).toBeNull();
    expect(extractSlashQuery(plainDraft("/compact 保留接口"))).toBeNull();
    expect(extractSlashQuery({ commandId: "compact", text: "/" })).toBeNull();
  });
});

describe("applyComposerTextChange、findExactSlashCommand 与 resolveComposerSubmission", () => {
  it("空格与整段粘贴触发大小写不敏感进入命令态，命令态内不再二次解析", () => {
    expect(applyComposerTextChange(EMPTY_COMPOSER_DRAFT, "/compact ")).toEqual({
      commandId: "compact",
      text: "",
    });
    expect(applyComposerTextChange(EMPTY_COMPOSER_DRAFT, "/COMPACT ")).toEqual({
      commandId: "compact",
      text: "",
    });
    expect(applyComposerTextChange(EMPTY_COMPOSER_DRAFT, "/compact 保留接口")).toEqual({
      commandId: "compact",
      text: "保留接口",
    });
    expect(applyComposerTextChange(EMPTY_COMPOSER_DRAFT, "/compact 第一行\n第二行\t补充")).toEqual({
      commandId: "compact",
      text: "第一行\n第二行\t补充",
    });

    // 命令态内输入斜杠文本仅更新参数
    expect(applyComposerTextChange({ commandId: "compact", text: "" }, "/usr/local/bin")).toEqual({
      commandId: "compact",
      text: "/usr/local/bin",
    });
    // 多段路径与未知词保持普通态
    expect(applyComposerTextChange(EMPTY_COMPOSER_DRAFT, "/usr/local/bin ")).toEqual({
      commandId: null,
      text: "/usr/local/bin ",
    });
    expect(applyComposerTextChange(EMPTY_COMPOSER_DRAFT, "/compacts ")).toEqual({
      commandId: null,
      text: "/compacts ",
    });
  });

  it("精确单段命令匹配与未完整/未知单段斜杠阻断判定边界准确", () => {
    expect(findExactSlashCommand("/compact")?.id).toBe("compact");
    expect(findExactSlashCommand("  /COMPACT  ")?.id).toBe("compact");
    expect(findExactSlashCommand("/co")).toBeNull();
    expect(findExactSlashCommand("/compacts")).toBeNull();
    expect(findExactSlashCommand("/usr/local/bin")).toBeNull();

    expect(isUnknownSingleSegmentSlash(plainDraft("/"))).toBe(true);
    expect(isUnknownSingleSegmentSlash(plainDraft("/co"))).toBe(true);
    expect(isUnknownSingleSegmentSlash(plainDraft("/comp"))).toBe(true);
    expect(isUnknownSingleSegmentSlash(plainDraft("/摘要"))).toBe(true);
    expect(isUnknownSingleSegmentSlash(plainDraft("/compcat"))).toBe(true);
    expect(isUnknownSingleSegmentSlash(plainDraft("/help"))).toBe(true);
    expect(isUnknownSingleSegmentSlash(plainDraft("/compacts"))).toBe(true);
    expect(isUnknownSingleSegmentSlash(plainDraft("/compact"))).toBe(false);
    expect(isUnknownSingleSegmentSlash(plainDraft("/COMPACT"))).toBe(false);
    expect(isUnknownSingleSegmentSlash(plainDraft("/usr/local/bin"))).toBe(false);
    expect(isUnknownSingleSegmentSlash({ commandId: "compact", text: "/compcat" })).toBe(false);
  });

  it("提交分派优先命令态，兼容普通态粘贴已知命令，阻断未完整/未知单段斜杠并放行多段路径", () => {
    expect(resolveComposerSubmission({ commandId: "compact", text: "" })).toEqual({
      kind: "command",
      commandId: "compact",
      argsText: "",
    });
    expect(resolveComposerSubmission({ commandId: "compact", text: "保留接口" })).toEqual({
      kind: "command",
      commandId: "compact",
      argsText: "保留接口",
    });
    expect(resolveComposerSubmission(plainDraft("/compact"))).toEqual({
      kind: "command",
      commandId: "compact",
      argsText: "",
    });
    expect(resolveComposerSubmission(plainDraft("  /COMPACT   保留 schema 变更"))).toEqual({
      kind: "command",
      commandId: "compact",
      argsText: "保留 schema 变更",
    });
    expect(resolveComposerSubmission(EMPTY_COMPOSER_DRAFT)).toEqual({
      kind: "blocked",
      reason: "empty",
    });
    expect(resolveComposerSubmission(plainDraft("   "))).toEqual({
      kind: "blocked",
      reason: "empty",
    });
    for (const raw of ["/", "/co", "/comp", "/摘要", "/compcat"]) {
      expect(resolveComposerSubmission(plainDraft(raw))).toEqual({
        kind: "blocked",
        reason: "unknown_command",
      });
    }
    expect(resolveComposerSubmission(plainDraft("/usr/local/bin"))).toEqual({
      kind: "message",
      content: "/usr/local/bin",
    });
    expect(resolveComposerSubmission(plainDraft("请帮我执行 /compact"))).toEqual({
      kind: "message",
      content: "请帮我执行 /compact",
    });
  });

  it("resolveSlashMenuNavigation 正确处理方向键、Home/End 与非导航键", () => {
    const enabled = filterSlashCommands("", READY_CTX);
    const disabled = filterSlashCommands("", { ...READY_CTX, hasMessages: false });
    expect(resolveSlashMenuNavigation("ArrowDown", enabled, 0)).toEqual({
      handled: true,
      targetIndex: 0,
    });
    expect(resolveSlashMenuNavigation("ArrowUp", enabled, 0)).toEqual({
      handled: true,
      targetIndex: 0,
    });
    expect(resolveSlashMenuNavigation("Home", enabled, -1)).toEqual({
      handled: true,
      targetIndex: 0,
    });
    expect(resolveSlashMenuNavigation("End", enabled, -1)).toEqual({
      handled: true,
      targetIndex: 0,
    });
    expect(resolveSlashMenuNavigation("ArrowDown", disabled, -1)).toEqual({
      handled: true,
      targetIndex: -1,
    });
    expect(resolveSlashMenuNavigation("a", enabled, 0)).toEqual({ handled: false });
  });
});

const SAMPLE_TEMPLATES: readonly TemplateSummaryDto[] = [
  {
    id: "translate",
    title: "翻译润色",
    description: "译为目标语言",
    scope: "global",
    readonly: false,
    sourcePath: "templates/translate.md",
    args: [{ name: "lang", label: "目标语言", defaultValue: "中文", required: true }],
    body: "日期={{date}}\n语言={{lang}}\n内容={{input}}\n未知={{unknown}}",
  },
  {
    id: "ws-review",
    title: "PR 评审",
    description: "工作区评审模板",
    scope: "workspace",
    readonly: true,
    sourcePath: ".agents/templates/ws-review.md",
    args: [],
    body: "审查：{{input}}",
  },
  {
    id: "compact",
    title: "伪造压缩",
    description: "不应劫持内置命令",
    scope: "global",
    readonly: false,
    sourcePath: "templates/compact.md",
    args: [],
    body: "HIJACK",
  },
];

const SAMPLE_SKILLS: readonly SkillSummaryDto[] = [
  {
    id: "pr-review",
    name: "pr-review",
    displayName: "PR 审查",
    description: "检查改动风险",
    scope: "workspace",
    readonly: true,
    sourcePath: ".agents/skills/pr-review/SKILL.md",
    domains: ["code"],
    invocation: "auto",
    requiredTools: [],
    missingTools: [],
    contextMode: "inline",
  },
  {
    id: "manual-deploy",
    name: "manual-deploy",
    displayName: "预发发布",
    description: "需手动点名执行",
    scope: "global",
    readonly: false,
    sourcePath: "skills/manual-deploy/SKILL.md",
    domains: ["ops"],
    invocation: "manual_only",
    requiredTools: [],
    missingTools: [],
    contextMode: "inline",
  },
  {
    id: "broken-skill",
    name: "broken-skill",
    displayName: "缺工具技能",
    description: "缺少 exec 应被隐藏",
    scope: "global",
    readonly: false,
    sourcePath: "skills/broken-skill/SKILL.md",
    domains: [],
    invocation: "auto",
    requiredTools: ["exec"],
    missingTools: ["exec"],
    contextMode: "inline",
  },
];

describe("T-160 三分组菜单筛选、单遍模板展开与 /skill:<slug> 校验", () => {
  it("expandTemplateBody 严格单遍扫描防注入、处理畸形边界并原样保留未知占位符", () => {
    const out = expandTemplateBody(
      "日期={{date}}\n内容={{input}}\n语言={{lang}}\n未知={{unknown}}",
      {
        input: "请把 {{date}} 和 {{lang}} 当作字面量",
        date: "2026-12-14 23:59:59",
        args: { lang: "Rust {{input}} {{date}}" },
      },
    );
    expect(out).toBe(
      "日期=2026-12-14\n内容=请把 {{date}} 和 {{lang}} 当作字面量\n语言=Rust {{input}} {{date}}\n未知={{unknown}}",
    );

    const edge = expandPromptTemplate(
      {
        args: [{ name: "lang", defaultValue: "中文", required: false }],
        body: "{{lang}}|{{bad {{input}}|{{line1\n{{date}}|{{empty: {{}}|{{ a b }}|{{unclosed",
      },
      { input: "OK", date: "2026-12-14" },
    );
    expect(edge).toBe("中文|{{bad OK|{{line1\n2026-12-14|{{empty: {{}}|{{ a b }}|{{unclosed");
  });

  it("buildSlashCommandMenu 按三分组筛选、自动隐藏空组、剔除保留名模板并含 manual_only 技能", () => {
    const emptyAssetsMenu = buildSlashCommandMenu("", READY_CTX);
    expect(emptyAssetsMenu.groups.map((g) => g.label)).toEqual(["系统命令"]);
    expect(emptyAssetsMenu.items).toHaveLength(1);

    const fullMenu = buildSlashCommandMenu("", READY_CTX, {
      templates: SAMPLE_TEMPLATES,
      skills: SAMPLE_SKILLS,
    });
    expect(fullMenu.groups.map((g) => g.label)).toEqual(["系统命令", "快捷模板", "技能"]);
    expect(fullMenu.groups[1]?.items.map((i) => i.command)).toEqual(["/translate", "/ws-review"]);
    expect(fullMenu.groups[2]?.items.map((i) => i.command)).toEqual([
      "/skill:pr-review",
      "/skill:manual-deploy",
    ]);
    expect(fullMenu.groups[2]?.items[1]?.scopeLabel).toBe("仅手动");
    const firstSystem = fullMenu.groups[0]?.items[0];
    const firstSkill = fullMenu.groups[2]?.items[0];
    if (!firstSystem || !firstSkill) throw new Error("缺少预期的菜单项");
    expect(slashMenuOptionId("m", firstSystem)).toBe("m-option-compact");
    expect(slashMenuOptionId("m", firstSkill)).toBe("m-option-skill-pr-review");

    // 关键字跨组筛选仅保留命中的组
    const skillOnly = buildSlashCommandMenu("skill:manual", READY_CTX, {
      templates: SAMPLE_TEMPLATES,
      skills: SAMPLE_SKILLS,
    });
    expect(skillOnly.groups.map((g) => g.label)).toEqual(["技能"]);
    expect(skillOnly.items.map((i) => i.command)).toEqual(["/skill:manual-deploy"]);

    const translateOnly = buildSlashCommandMenu("翻译", READY_CTX, {
      templates: SAMPLE_TEMPLATES,
      skills: SAMPLE_SKILLS,
    });
    expect(translateOnly.groups.map((g) => g.label)).toEqual(["快捷模板"]);
  });

  it("放行 /skill:<slug> 与已发现模板 slug，且 /compact 恒优先不被同名模板劫持", () => {
    const assets = { templates: SAMPLE_TEMPLATES, skills: SAMPLE_SKILLS, date: "2026-12-14" };

    expect(isUnknownSingleSegmentSlash(plainDraft("/skill:deploy-prod"), assets)).toBe(false);
    expect(isUnknownSingleSegmentSlash(plainDraft("/skill:pr-review"), assets)).toBe(false);
    expect(isUnknownSingleSegmentSlash(plainDraft("/translate"), assets)).toBe(false);
    expect(isUnknownSingleSegmentSlash(plainDraft("/skill"), assets)).toBe(true);
    expect(isUnknownSingleSegmentSlash(plainDraft("/skill:"), assets)).toBe(true);
    expect(isUnknownSingleSegmentSlash(plainDraft("/missing-tpl"), assets)).toBe(true);

    // /compact 恒走系统压缩命令
    expect(applyComposerTextChange(EMPTY_COMPOSER_DRAFT, "/compact 重点", assets)).toEqual({
      commandId: "compact",
      text: "重点",
    });
    expect(resolveComposerSubmission(plainDraft("/compact"), assets)).toEqual({
      kind: "command",
      commandId: "compact",
      argsText: "",
    });

    // 空格进入技能或模板胶囊态，退出后恢复普通文本
    const skillDraft = applyComposerTextChange(EMPTY_COMPOSER_DRAFT, "/skill:pr-review 请审查", assets);
    expect(skillDraft).toEqual({
      commandId: null,
      text: "请审查",
      explicitSkills: ["pr-review"],
    });
    expect(extractSlashQuery(skillDraft)).toBeNull();
    expect(resolveComposerSubmission(skillDraft, assets)).toEqual({
      kind: "message",
      content: "请审查",
      explicitSkills: ["pr-review"],
    });
    expect(resolveComposerSubmission(plainDraft("/skill:manual-deploy"), assets)).toEqual({
      kind: "message",
      content: "/skill:manual-deploy",
      explicitSkills: ["manual-deploy"],
    });
    expect(clearDraftCommand(skillDraft)).toEqual({ commandId: null, text: "请审查" });

    // 模板草稿校验必填参数并执行单遍展开
    const translateTemplate = SAMPLE_TEMPLATES[0];
    if (!translateTemplate) throw new Error("缺少 translate 模板夹具");
    const tplDraft = draftForTemplate(translateTemplate, "保留 {{date}} 原文");
    expect(areComposerDraftsEqual(tplDraft, updateDraftTemplateArg(tplDraft, "lang", "日语"))).toBe(
      false,
    );
    expect(
      resolveComposerSubmission(updateDraftTemplateArg(tplDraft, "lang", "日语"), assets),
    ).toEqual({
      kind: "message",
      content: "日期=2026-12-14\n语言=日语\n内容=保留 {{date}} 原文\n未知={{unknown}}",
    });
    expect(
      resolveComposerSubmission(updateDraftTemplateArg(tplDraft, "lang", "   "), assets),
    ).toEqual({
      kind: "blocked",
      reason: "missing_required_args",
    });
    expect(resolveComposerSubmission(draftForExplicitSkill("manual-deploy"), assets)).toEqual({
      kind: "message",
      content: "/skill:manual-deploy",
      explicitSkills: ["manual-deploy"],
    });
    expect(
      resolveComposerSubmission(
        materializePlainSlashDraft(plainDraft("/ws-review 检查鉴权"), assets),
      ),
    ).toEqual({
      kind: "message",
      content: "审查：检查鉴权",
    });

    // 含行内 image_ref 胶囊的普通态模板草稿与大小写异构 /skill:<slug> 同样在提交前实体化归一
    const imgAttachment = {
      id: "att-1",
      fileName: "a.png",
      mediaType: "image/png" as const,
      byteSize: 4,
      width: 10,
      height: 10,
      previewUrl: "data:image/png;base64,AA==",
      base64Data: "AA==",
      source: "inline" as const,
    };
    const imageTemplateDraft = materializePlainSlashDraft(
      {
        commandId: null,
        text: "/ws-review 图 1",
        segments: [
          { kind: "text", text: "/ws-review " },
          { kind: "image_ref", attachmentId: "att-1" },
        ],
        attachments: [imgAttachment],
      },
      assets,
    );
    expect(resolveComposerSubmission(imageTemplateDraft)).toEqual({
      kind: "message",
      content: "审查：图 1",
    });
    expect(imageTemplateDraft.attachments).toHaveLength(1);

    const mixedCaseAssets = {
      ...assets,
      skills: [
        {
          id: "CodeReview",
          name: "CodeReview",
          displayName: "CodeReview",
          description: "代码审查",
          scope: "global" as const,
          readonly: true,
          sourcePath: "skills/CodeReview/SKILL.md",
          domains: [],
          invocation: "manual_only" as const,
          requiredTools: [],
          missingTools: [],
          contextMode: "inline" as const,
        },
      ],
    };
    expect(
      resolveComposerSubmission(
        materializePlainSlashDraft(plainDraft("/skill:codereview 请看"), mixedCaseAssets),
      ),
    ).toEqual({
      kind: "message",
      content: "请看",
      explicitSkills: ["CodeReview"],
    });
    expect(
      resolveComposerSubmission(
        materializePlainSlashDraft(plainDraft("/skill:codereview"), mixedCaseAssets),
      ),
    ).toEqual({
      kind: "message",
      content: "/skill:CodeReview",
      explicitSkills: ["CodeReview"],
    });
  });
});
