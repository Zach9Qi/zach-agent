// @vitest-environment node
import { describe, expect, it } from "vitest";

import type { SecurityPolicyDto } from "@/types/ipc-policy";
import type { PromptAssetsSnapshotDto } from "@/types/ipc-prompts";

import {
  evaluateSettingsSearch,
  SEARCH_EXAMPLE_KEYWORDS,
  SETTINGS_TABS,
  type SettingsSearchMatch,
} from "./settings-index";

function hasAnyMatch(match: SettingsSearchMatch): boolean {
  return (
    match.general ||
    match.providers ||
    match.prompts ||
    match.securityMode ||
    match.securityProtectedPaths ||
    match.securityWorkspaceTrust ||
    match.about
  );
}

describe("settings-index 搜索语料与静态设置项一致性守卫", () => {
  it("全部设置分类名称与空搜索态示例提示词均能命中至少一个分类，且无冗余分类副标题字段", () => {
    expect(SETTINGS_TABS.map((tab) => tab.id)).toEqual([
      "general",
      "providers",
      "prompts",
      "security",
      "about",
    ]);
    for (const tab of SETTINGS_TABS) {
      expect("description" in tab).toBe(false);
      expect(hasAnyMatch(evaluateSettingsSearch(tab.label, [], null)), `分类标题：${tab.label}`).toBe(
        true,
      );
    }

    for (const keyword of SEARCH_EXAMPLE_KEYWORDS) {
      expect(
        hasAnyMatch(evaluateSettingsSearch(keyword, [], null)),
        `空搜索态示例词：${keyword}`,
      ).toBe(true);
    }

    // 空白查询保持全量可见（所有分类为 true），不相关词不得误命中任何分类。
    const emptyMatch = evaluateSettingsSearch("   ", [], null);
    expect(
      emptyMatch.general &&
        emptyMatch.generalAppearance &&
        emptyMatch.generalExecution &&
        emptyMatch.generalCompaction &&
        emptyMatch.generalTerminal &&
        emptyMatch.providers &&
        emptyMatch.prompts &&
        emptyMatch.promptsPresets &&
        emptyMatch.promptsRules &&
        emptyMatch.promptsSkills &&
        emptyMatch.promptsTemplates &&
        emptyMatch.securityMode &&
        emptyMatch.securityProtectedPaths &&
        emptyMatch.securityWorkspaceTrust &&
        emptyMatch.about,
    ).toBe(true);
    expect(hasAnyMatch(evaluateSettingsSearch("不存在的设置词xyz", [], null))).toBe(false);
  });

  it("全量静态分组标题、设置项标签与中文连写短语均准确路由到所属分类", () => {
    const expectedRoutes: ReadonlyArray<{
      query: string;
      check: (match: SettingsSearchMatch) => boolean;
    }> = [
      { query: "外观", check: (m) => m.general && m.generalAppearance && !m.generalExecution },
      { query: "主题外观", check: (m) => m.general && m.generalAppearance },
      { query: "跟随系统", check: (m) => m.general && m.generalAppearance },
      { query: "步数", check: (m) => m.general && m.generalExecution && !m.generalAppearance },
      { query: "单轮步数上限", check: (m) => m.general && m.generalExecution },
      { query: "单轮最大步数", check: (m) => m.general && m.generalExecution },
      { query: "执行", check: (m) => m.general && m.generalExecution },
      { query: "不限", check: (m) => m.general && m.generalExecution },
      {
        query: "上下文压缩",
        check: (m) =>
          m.general && m.generalCompaction && !m.generalAppearance && !m.generalExecution,
      },
      { query: "自动压缩上下文", check: (m) => m.general && m.generalCompaction },
      { query: "自动压缩触发阈值", check: (m) => m.general && m.generalCompaction },
      { query: "compact", check: (m) => m.general && m.generalCompaction },
      {
        query: "Git Bash",
        check: (m) => m.general && m.generalTerminal && !m.generalAppearance && !m.generalExecution,
      },
      { query: "终端", check: (m) => m.general && m.generalTerminal },
      { query: "shell", check: (m) => m.general && m.generalTerminal },
      { query: "PowerShell", check: (m) => m.general && m.generalTerminal },
      { query: "pwsh", check: (m) => m.general && m.generalTerminal },
      { query: "bash", check: (m) => m.general && m.generalTerminal },
      { query: "zsh", check: (m) => m.general && m.generalTerminal },
      { query: "模型广场", check: (m) => m.providers },
      { query: "已添加服务商", check: (m) => m.providers },
      { query: "添加服务商", check: (m) => m.providers },
      { query: "模型测试", check: (m) => m.providers },
      { query: "默认模型与思考", check: (m) => m.providers },
      { query: "默认模型", check: (m) => m.providers },
      { query: "最近使用", check: (m) => m.providers },
      { query: "指定模型", check: (m) => m.providers },
      { query: "默认思考等级", check: (m) => m.providers },
      { query: "思考等级", check: (m) => m.providers },
      { query: "推理强度", check: (m) => m.providers },
      { query: "批量测试", check: (m) => m.providers },
      { query: "连通性", check: (m) => m.providers },
      { query: "搜索模型", check: (m) => m.providers },
      { query: "模型与连接", check: (m) => m.providers },
      { query: "模型与连接配置", check: (m) => m.providers },
      { query: "新增连接配置", check: (m) => m.providers },
      { query: "服务商", check: (m) => m.providers },
      { query: "接口类型", check: (m) => m.providers },
      { query: "高级", check: (m) => m.providers },
      { query: "最大输出 Token", check: (m) => m.providers },
      { query: "上下文窗口", check: (m) => m.providers },
      { query: "模型上下文窗口", check: (m) => m.providers },
      { query: "modelOverrides", check: (m) => m.providers },
      { query: "API 密钥", check: (m) => m.providers },
      { query: "系统钥匙串", check: (m) => m.providers },
      { query: "同步可用模型", check: (m) => m.providers },
      {
        query: "安全与权限",
        check: (m) =>
          m.securityMode && m.securityProtectedPaths && m.securityWorkspaceTrust,
      },
      { query: "默认权限模式", check: (m) => m.securityMode },
      { query: "新会话默认权限模式", check: (m) => m.securityMode },
      { query: "仅查看", check: (m) => m.securityMode },
      { query: "标准协作", check: (m) => m.securityMode },
      { query: "完全自主", check: (m) => m.securityMode },
      { query: "read_only", check: (m) => m.securityMode },
      { query: "auto_edit", check: (m) => m.securityMode },
      { query: "full_auto", check: (m) => m.securityMode },
      { query: "敏感文件保护", check: (m) => m.securityProtectedPaths },
      { query: "保护路径", check: (m) => m.securityProtectedPaths },
      { query: "新增敏感文件保护路径", check: (m) => m.securityProtectedPaths },
      { query: "恢复默认", check: (m) => m.securityProtectedPaths },
      { query: "protectedPaths", check: (m) => m.securityProtectedPaths },
      { query: "工作区持久信任", check: (m) => m.securityWorkspaceTrust },
      { query: "工作区信任", check: (m) => m.securityWorkspaceTrust },
      { query: "命令前缀", check: (m) => m.securityWorkspaceTrust },
      { query: "额外目录", check: (m) => m.securityWorkspaceTrust },
      { query: "外部工具", check: (m) => m.securityWorkspaceTrust },
      { query: "command prefix", check: (m) => m.securityWorkspaceTrust },
      { query: "extraDirs", check: (m) => m.securityWorkspaceTrust },
      { query: "allowedTools", check: (m) => m.securityWorkspaceTrust },
      { query: "内容信任", check: (m) => m.securityWorkspaceTrust },
      { query: "工作区规则与技能内容信任", check: (m) => m.securityWorkspaceTrust },
      { query: "contentTrust", check: (m) => m.securityWorkspaceTrust },
      { query: "关于", check: (m) => m.about },
      { query: "运行环境", check: (m) => m.about },
      { query: "版本信息", check: (m) => m.about },
      {
        query: "指令与技能",
        check: (m) =>
          m.prompts &&
          m.promptsPresets &&
          m.promptsRules &&
          m.promptsSkills &&
          m.promptsTemplates,
      },
      { query: "全局设置", check: (m) => m.prompts && m.promptsPresets && !m.promptsRules },
      { query: "角色预设", check: (m) => m.prompts && m.promptsPresets },
      { query: "个人画像", check: (m) => m.prompts && m.promptsPresets },
      { query: "外置指令", check: (m) => m.prompts && m.promptsPresets },
      { query: "延长缓存保留", check: (m) => m.prompts && m.promptsPresets && !m.promptsRules },
      { query: "缓存保留", check: (m) => m.prompts && m.promptsPresets },
      { query: "提示词缓存", check: (m) => m.prompts && m.promptsPresets },
      { query: "extendedPromptCacheTtl", check: (m) => m.prompts && m.promptsPresets },
      { query: "1h", check: (m) => m.prompts && m.promptsPresets },
      { query: "12h", check: (m) => m.prompts && m.promptsPresets },
      { query: "24h", check: (m) => m.prompts && m.promptsPresets },
      { query: "全局规则", check: (m) => m.prompts && m.promptsRules && !m.promptsPresets },
      { query: "工作区规则", check: (m) => m.prompts && m.promptsRules && !m.promptsPresets },
      { query: "代码助手", check: (m) => m.prompts && m.promptsPresets },
      { query: "技能", check: (m) => m.prompts && m.promptsSkills },
      {
        query: "全局技能",
        check: (m) =>
          m.prompts &&
          m.promptsSkills &&
          !m.promptsPresets &&
          !m.promptsRules &&
          !m.promptsTemplates,
      },
      {
        query: "工作区技能",
        check: (m) =>
          m.prompts &&
          m.promptsSkills &&
          !m.promptsPresets &&
          !m.promptsRules &&
          !m.promptsTemplates,
      },
      {
        query: "导入技能",
        check: (m) =>
          m.prompts &&
          m.promptsSkills &&
          !m.promptsPresets &&
          !m.promptsRules &&
          !m.promptsTemplates,
      },
      { query: "仅手动", check: (m) => m.prompts && m.promptsSkills },
      {
        query: "快捷模板",
        check: (m) =>
          m.prompts &&
          m.promptsTemplates &&
          !m.promptsPresets &&
          !m.promptsRules &&
          !m.promptsSkills,
      },
      { query: "全局快捷模板", check: (m) => m.prompts && m.promptsTemplates },
      { query: "工作区快捷模板", check: (m) => m.prompts && m.promptsTemplates },
      { query: "单遍展开", check: (m) => m.prompts && m.promptsTemplates },
    ];

    for (const { query, check } of expectedRoutes) {
      const result = evaluateSettingsSearch(query, [], null);
      expect(check(result), `查询“${query}”未命中预期分类：${JSON.stringify(result)}`).toBe(true);
    }
  });

  it("已删除控件词不再命中模型与连接分类", () => {
    const removedKeywords = [
      "协议类型",
      "系统提示词角色",
      "输出上限字段",
      "会话状态模式",
      "钥匙串状态",
      "清除密钥",
      "展示名称",
    ];
    for (const removed of removedKeywords) {
      const result = evaluateSettingsSearch(removed, [], null);
      expect(result.providers, `已删除词“${removed}”不应命中 providers`).toBe(false);
    }
    for (const removedGeneral of ["图片保留期限", "attachmentRetentionDays"]) {
      const result = evaluateSettingsSearch(removedGeneral, [], null);
      expect(result.general, `已删除通用设置词“${removedGeneral}”不应命中 general`).toBe(false);
    }
  });

  it("已废止的旧安全规则与风险等级词不再命中安全分组，且动态信任项与保护路径支持检索", () => {
    const obsoleteSecurityKeywords = [
      "自定义规则",
      "高风险",
      "低风险",
      "中风险",
      "内置工具默认权限",
      "高危终端命令拦截",
      "禁止访问的路径",
      "新增禁止访问路径",
      "默认放行",
    ];
    for (const removed of obsoleteSecurityKeywords) {
      const result = evaluateSettingsSearch(removed, [], null);
      expect(result.securityMode, `旧词“${removed}”不应命中 securityMode`).toBe(false);
      expect(result.securityProtectedPaths, `旧词“${removed}”不应命中 securityProtectedPaths`).toBe(
        false,
      );
      expect(result.securityWorkspaceTrust, `旧词“${removed}”不应命中 securityWorkspaceTrust`).toBe(
        false,
      );
    }

    const policy: SecurityPolicyDto = {
      defaultMode: "auto_edit",
      protectedPaths: ["**/.custom-vault"],
      defaultProtectedPaths: ["**/.env"],
      workspaceTrust: {
        "/repo/client-alpha": {
          commandPrefixes: [{ shell: "gitBash", prefix: ["cargo", "check"] }],
          extraDirs: [{ canonicalDir: "/opt/shared-assets", access: "read" }],
          allowedTools: ["mcp_slack_post"],
          contentTrust: "trusted",
        },
      },
    };

    const byProtectedPattern = evaluateSettingsSearch("custom-vault", [], policy);
    expect(byProtectedPattern.securityProtectedPaths).toBe(true);
    expect(byProtectedPattern.securityMode).toBe(false);

    for (const trustQuery of [
      "/repo/client-alpha",
      "Git Bash",
      "cargo check",
      "/opt/shared-assets",
      "mcp_slack_post",
      "已信任",
    ]) {
      const m = evaluateSettingsSearch(trustQuery, [], policy);
      expect(m.securityWorkspaceTrust, `动态工作区信任查询“${trustQuery}”应命中`).toBe(true);
      expect(m.securityMode).toBe(false);
    }
  });

  it("支持按动态角色预设、规则、技能与快捷模板名称、ID 及元数据跨分类检索", () => {
    const promptAssets: PromptAssetsSnapshotDto = {
      workspaceRoot: "/repo/client-alpha",
      workspaceTrusted: true,
      settings: { defaultPresetId: "rust-mentor", externalInstructionsEnabled: true, extendedPromptCacheTtl: false },
      presets: [
        {
          id: "rust-mentor",
          name: "Rust 安全导师",
          description: "聚焦生命周期与零拷贝设计",
          scope: "global",
          readonly: false,
          enabled: true,
          body: "Focus on lifetimes",
          defaultModel: "claude-sonnet-4-5",
        },
      ],
      rules: [
        {
          id: "sqlx-strict",
          title: "SQLx 查询强校验",
          description: "禁止裸拼 SQL 字符串",
          enabled: true,
          scope: "global",
          readonly: false,
          sourcePath: "rules/sqlx-strict.md",
          paths: ["crates/storage-sqlite/**/*.rs"],
          body: "Always bind parameters",
        },
      ],
      skills: [
        {
          id: "tauri-audit",
          name: "tauri-audit",
          displayName: "桌面边界审计",
          description: "核查 IPC 权限与沙箱路径",
          scope: "workspace",
          readonly: true,
          sourcePath: ".agents/skills/tauri-audit/SKILL.md",
          domains: ["desktop-ipc", "capability"],
          invocation: "manual_only",
          requiredTools: [],
          missingTools: [],
          contextMode: "inline",
        },
      ],
      templates: [
        {
          id: "pr-summary",
          title: "变更摘要生成",
          description: "输出改动清单与门禁结果",
          scope: "global",
          readonly: false,
          sourcePath: "templates/pr-summary.md",
          args: [{ name: "module", label: "目标模块", required: true }],
          body: "Summarize {{module}} {{input}}",
        },
      ],
      diagnostics: [],
    };

    for (const presetQuery of ["Rust 安全导师", "rust-mentor", "零拷贝"]) {
      const m = evaluateSettingsSearch(presetQuery, [], null, promptAssets);
      expect(m.promptsPresets, `预设查询“${presetQuery}”应命中 promptsPresets`).toBe(true);
      expect(m.promptsRules).toBe(false);
    }

    for (const ruleQuery of ["SQLx 查询强校验", "sqlx-strict", "storage-sqlite"]) {
      const m = evaluateSettingsSearch(ruleQuery, [], null, promptAssets);
      expect(m.promptsRules, `规则查询“${ruleQuery}”应命中 promptsRules`).toBe(true);
      expect(m.promptsPresets).toBe(false);
    }

    for (const skillQuery of ["桌面边界审计", "tauri-audit", "desktop-ipc"]) {
      const m = evaluateSettingsSearch(skillQuery, [], null, promptAssets);
      expect(m.promptsSkills, `技能查询“${skillQuery}”应命中 promptsSkills`).toBe(true);
      expect(m.promptsTemplates).toBe(false);
    }

    for (const tplQuery of ["变更摘要生成", "/pr-summary", "目标模块"]) {
      const m = evaluateSettingsSearch(tplQuery, [], null, promptAssets);
      expect(m.promptsTemplates, `模板查询“${tplQuery}”应命中 promptsTemplates`).toBe(true);
      expect(m.promptsSkills).toBe(false);
    }
  });
});
