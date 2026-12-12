// @vitest-environment node
import { describe, expect, it } from "vitest";

import {
  applyComposerTextChange,
  areComposerDraftsEqual,
  EMPTY_COMPOSER_DRAFT,
  extractSlashQuery,
  filterSlashCommands,
  findExactSlashCommand,
  getSlashCommand,
  isUnknownSingleSegmentSlash,
  plainDraft,
  resolveComposerSubmission,
  resolveSlashMenuNavigation,
  SLASH_COMMANDS,
  slashCommandOptionId,
  type SlashCommandContext,
} from "./slash-commands";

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
    ["非桌面预览", { isDesktop: false }, false, "仅桌面应用可用"],
    ["空对话", { hasMessages: false }, false, "当前对话暂无历史消息"],
    ["流式生成中", { isStreaming: true }, false, "请先等待或停止生成"],
    ["手动压缩中", { isManualCompacting: true }, false, "正在压缩上下文"],
    ["会话加载中", { sessionLoading: true }, false, "正在加载对话"],
    ["工作区保存中", { workspaceSaving: true }, false, "正在保存工作区"],
    ["权限模式切换中", { approvalModeSaving: true }, false, "正在切换权限模式"],
    ["回退执行中", { rewindBusy: true }, false, "正在执行回退"],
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
