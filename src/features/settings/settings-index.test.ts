// @vitest-environment node
import { describe, expect, it } from "vitest";

import type { SecurityPolicyDto } from "@/types/ipc-policy";

import {
  evaluateSettingsSearch,
  PROVIDERS_UI_KEYWORDS,
  SEARCH_EXAMPLE_KEYWORDS,
  SETTINGS_TABS,
  type SettingsSearchMatch,
} from "./settings-index";

// 通过 Vite ?raw glob 读取设置域非测试源码（排除 settings-index.ts 自身），避免引入 Node 类型。
const SETTINGS_UI_SOURCES = import.meta.glob<string>(
  [
    "/src/features/settings/*.{ts,tsx}",
    "!/src/features/settings/*.test.*",
    "!/src/features/settings/settings-index.ts",
  ],
  { query: "?raw", import: "default", eager: true },
);

function hasAnyMatch(match: SettingsSearchMatch): boolean {
  return (
    match.general ||
    match.providers ||
    match.securityMode ||
    match.securityProtectedPaths ||
    match.securityWorkspaceTrust ||
    match.about
  );
}

describe("settings-index 搜索语料与静态设置项一致性守卫", () => {
  it("全部设置分类名称与空搜索态示例提示词均能命中至少一个分类，且无冗余分类副标题字段", () => {
    expect(SETTINGS_TABS.map((tab) => tab.id)).toEqual(["general", "providers", "security", "about"]);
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
        emptyMatch.generalAttachment &&
        emptyMatch.generalTerminal &&
        emptyMatch.providers &&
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
        query: "图片保留期限",
        check: (m) => m.general && m.generalAttachment && !m.generalAppearance && !m.generalTerminal,
      },
      { query: "永久保留", check: (m) => m.general && m.generalAttachment },
      { query: "attachmentRetentionDays", check: (m) => m.general && m.generalAttachment },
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
      { query: "关于", check: (m) => m.about },
      { query: "运行环境", check: (m) => m.about },
      { query: "版本信息", check: (m) => m.about },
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
    ];
    for (const removed of removedKeywords) {
      const result = evaluateSettingsSearch(removed, [], null);
      expect(result.providers, `已删除词“${removed}”不应命中 providers`).toBe(false);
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
    ]) {
      const m = evaluateSettingsSearch(trustQuery, [], policy);
      expect(m.securityWorkspaceTrust, `动态工作区信任查询“${trustQuery}”应命中`).toBe(true);
      expect(m.securityMode).toBe(false);
    }
  });

  it("PROVIDERS_UI_KEYWORDS 每一项均真实出现在设置域非测试源码或 providers 分类元信息中", () => {
    const sourceEntries = Object.entries(SETTINGS_UI_SOURCES);
    expect(sourceEntries.length).toBeGreaterThanOrEqual(5);
    expect(SETTINGS_UI_SOURCES["/src/features/settings/ProviderProfileDialog.tsx"]).toBeDefined();
    expect(SETTINGS_UI_SOURCES["/src/features/settings/ProviderModelsGroup.tsx"]).toBeDefined();
    expect(SETTINGS_UI_SOURCES["/src/features/settings/ProviderProfilesSection.tsx"]).toBeDefined();

    const providersTab = SETTINGS_TABS.find((tab) => tab.id === "providers");
    expect(providersTab).toBeDefined();

    const corpus = [
      providersTab?.label ?? "",
      ...sourceEntries.map(([, content]) => content),
    ].join("\n");

    for (const keyword of PROVIDERS_UI_KEYWORDS) {
      expect(
        corpus.includes(keyword),
        `PROVIDERS_UI_KEYWORDS 中的“${keyword}”未在 src/features/settings/ 非测试源码中找到，疑似残留死词`,
      ).toBe(true);
    }
  });
});
