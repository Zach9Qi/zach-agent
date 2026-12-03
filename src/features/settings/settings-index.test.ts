import { describe, expect, it } from "vitest";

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
    match.securityBuiltin ||
    match.securityCustomRules ||
    match.securityDeniedPaths ||
    match.about
  );
}

describe("settings-index 搜索语料与静态设置项一致性守卫", () => {
  it("全部设置分类名称、描述与空搜索态示例提示词均能命中至少一个分类", () => {
    for (const tab of SETTINGS_TABS) {
      expect(hasAnyMatch(evaluateSettingsSearch(tab.label, [], null)), `分类标题：${tab.label}`).toBe(
        true,
      );
      expect(
        hasAnyMatch(evaluateSettingsSearch(tab.description, [], null)),
        `分类描述：${tab.description}`,
      ).toBe(true);
    }

    for (const keyword of SEARCH_EXAMPLE_KEYWORDS) {
      expect(
        hasAnyMatch(evaluateSettingsSearch(keyword, [], null)),
        `空搜索态示例词：${keyword}`,
      ).toBe(true);
    }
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
      { query: "单轮最大步数", check: (m) => m.general && m.generalExecution },
      { query: "执行", check: (m) => m.general && m.generalExecution },
      { query: "不限", check: (m) => m.general && m.generalExecution },
      { query: "模型与连接", check: (m) => m.providers },
      { query: "模型与连接配置", check: (m) => m.providers },
      { query: "新增连接配置", check: (m) => m.providers },
      { query: "最大输出 Token", check: (m) => m.providers },
      { query: "API 密钥", check: (m) => m.providers },
      { query: "系统钥匙串", check: (m) => m.providers },
      { query: "同步可用模型", check: (m) => m.providers },
      { query: "安全与权限", check: (m) => m.securityBuiltin && m.securityCustomRules && m.securityDeniedPaths },
      { query: "默认工具权限", check: (m) => m.securityBuiltin },
      { query: "读取文件", check: (m) => m.securityBuiltin },
      { query: "列举目录", check: (m) => m.securityBuiltin },
      { query: "写入文件", check: (m) => m.securityBuiltin },
      { query: "编辑文件", check: (m) => m.securityBuiltin },
      { query: "受控终端", check: (m) => m.securityBuiltin },
      { query: "高危命令拒绝基线", check: (m) => m.securityBuiltin },
      { query: "强制开启", check: (m) => m.securityBuiltin },
      { query: "自定义审批规则", check: (m) => m.securityCustomRules },
      { query: "新增自定义规则", check: (m) => m.securityCustomRules },
      { query: "敏感路径禁用模式", check: (m) => m.securityDeniedPaths },
      { query: "禁用路径", check: (m) => m.securityDeniedPaths },
      { query: "新增禁用路径", check: (m) => m.securityDeniedPaths },
      { query: "关于", check: (m) => m.about },
      { query: "版本信息", check: (m) => m.about },
    ];

    for (const { query, check } of expectedRoutes) {
      const result = evaluateSettingsSearch(query, [], null);
      expect(check(result), `查询“${query}”未命中预期分类：${JSON.stringify(result)}`).toBe(true);
    }
  });
});
