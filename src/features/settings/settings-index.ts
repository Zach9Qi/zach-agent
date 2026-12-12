import { matchesQuery, tokenizeQuery } from "@/lib/search-query";
import type { SecurityPolicyDto, WorkspaceTrustEntryDto } from "@/types/ipc-policy";
import type { ProviderProfileDto } from "@/types/ipc-provider";
import type { SettingsTabId } from "@/types/ui-navigation";

import { formatPathAccessLabel, formatShellDisplayLabel } from "./security-policy-draft";

export type { SettingsTabId };

export interface SettingsTabMeta {
  id: SettingsTabId;
  label: string;
}

export const SETTINGS_TABS: readonly SettingsTabMeta[] = [
  { id: "general", label: "通用" },
  { id: "providers", label: "模型广场" },
  { id: "security", label: "安全与权限" },
  { id: "about", label: "关于" },
];

// 空搜索态提示词单一真相源：UI 提示文案与结构测试共同引用，防止示例词搜不到自身。
export const SEARCH_EXAMPLE_KEYWORDS = [
  "外观",
  "步数",
  "模型",
  "密钥",
  "终端",
  "权限模式",
  "敏感文件保护",
  "工作区信任",
  "版本",
] as const;

export const GENERAL_APPEARANCE_KEYWORDS = [
  "通用",
  "外观主题与基础偏好",
  "外观",
  "主题外观",
  "主题",
  "深色",
  "浅色",
  "暗色",
  "亮色",
  "跟随系统",
  "自动匹配操作系统深浅模式",
  "配色",
  "general",
  "appearance",
  "theme",
  "dark",
  "light",
  "system",
].join(" ");

export const GENERAL_EXECUTION_KEYWORDS = [
  "通用",
  "执行",
  "单轮步数上限",
  "单轮最大步数",
  "最大步数",
  "执行步数",
  "步数",
  "步数上限",
  "不限",
  "不设上限",
  "工具循环",
  "general",
  "execution",
  "steps",
  "maxsteps",
  "max_steps",
  "unlimited",
].join(" ");

export const GENERAL_COMPACTION_KEYWORDS = [
  "通用",
  "上下文压缩",
  "自动压缩上下文",
  "自动压缩触发阈值",
  "自动压缩",
  "触发阈值",
  "上下文",
  "压缩",
  "阈值",
  "compact",
  "compaction",
  "auto compact",
  "autocompact",
  "threshold",
  "context",
  "general",
].join(" ");

export const GENERAL_TERMINAL_KEYWORDS = [
  "通用",
  "终端",
  "受控终端",
  "终端 shell",
  "默认 shell",
  "shell",
  "powershell",
  "windows powershell",
  "pwsh",
  "git bash",
  "bash",
  "zsh",
  "terminal",
  "general",
].join(" ");

export const GENERAL_ATTACHMENT_KEYWORDS = [
  "通用",
  "图片附件",
  "图片保留期限",
  "保留期限",
  "保留天数",
  "附件保留",
  "图片",
  "附件",
  "7 天",
  "30 天",
  "90 天",
  "永久保留",
  "attachment",
  "image",
  "retention",
  "attachmentRetentionDays",
  "general",
].join(" ");

// 静态界面控件与标签关键词：每项由 settings-index.test.ts 守卫核对真实存在于设置域非测试源码中。
export const PROVIDERS_UI_KEYWORDS = [
  "模型广场",
  "已添加服务商",
  "添加服务商",
  "快速添加",
  "服务商",
  "配置名称",
  "接口类型",
  "Base URL",
  "高级",
  "认证模式",
  "最大输出 Token",
  "流式用量统计",
  "API 密钥",
  "可用模型",
  "展示名称",
  "上下文窗口",
  "输出 Token 上限",
  "输入单价",
  "输出单价",
  "同步模型",
  "手动添加模型",
  "搜索模型",
  "模型测试",
  "批量测试",
  "连通性",
] as const;

const PROVIDERS_SYNONYM_KEYWORDS = [
  "模型与连接",
  "模型与连接配置",
  "新增连接配置",
  "新增配置",
  "系统钥匙串",
  "同步可用模型",
  "自定义模型",
  "可用模型列表",
  "网关",
  "连通测试",
  "测试连接",
  "maxOutputTokens",
  "上下文窗口覆写",
  "模型上下文窗口",
  "窗口覆写",
  "窗口上限",
  "单模型覆写",
  "模型单价",
  "定价",
  "modelOverrides",
  "context window",
  "contextWindow",
  "window",
  "model",
  "provider",
  "preset",
  "profile",
  "api",
  "key",
  "keychain",
  "base url",
  "sync",
  "custom",
  "advanced",
  "anthropic",
  "openai",
  "deepseek",
  "openrouter",
  "moonshot",
  "kimi",
  "zhipu",
  "dashscope",
  "qwen",
  "chat",
  "completions",
  "responses",
] as const;

export const PROVIDERS_SECTION_KEYWORDS = [
  ...PROVIDERS_UI_KEYWORDS,
  ...PROVIDERS_SYNONYM_KEYWORDS,
].join(" ");

export const SECURITY_MODE_KEYWORDS = [
  "安全与权限",
  "默认权限模式",
  "新会话默认权限模式",
  "权限模式",
  "仅查看",
  "标准协作",
  "完全自主",
  "read_only",
  "auto_edit",
  "full_auto",
  "defaultMode",
  "approvalMode",
  "security",
  "policy",
  "approval",
  "mode",
].join(" ");

export const SECURITY_PROTECTED_PATHS_KEYWORDS = [
  "安全与权限",
  "敏感文件保护",
  "保护路径",
  "敏感路径",
  "敏感文件",
  "新增敏感文件保护路径",
  "恢复默认",
  "高危破坏性命令",
  "glob",
  "security",
  "policy",
  "protectedPaths",
  "protected paths",
  "protected",
  "sensitive",
  "path",
  "pattern",
  ".env",
  "secrets",
  "pem",
  "key",
].join(" ");

export const SECURITY_WORKSPACE_TRUST_KEYWORDS = [
  "安全与权限",
  "工作区持久信任",
  "工作区信任",
  "命令前缀",
  "额外目录",
  "额外授权目录",
  "外部工具",
  "只读",
  "读写",
  "撤销",
  "清空",
  "workspaceTrust",
  "commandPrefixes",
  "command prefix",
  "extraDirs",
  "extra dir",
  "allowedTools",
  "allowed tool",
  "read",
  "write",
  "security",
  "policy",
  "workspace",
  "trust",
  "revoke",
].join(" ");

export const ABOUT_SECTION_KEYWORDS = [
  "关于",
  "运行环境",
  "版本信息",
  "桌面壳",
  "内核",
  "运行平台",
  "平台",
  "复制信息",
  "about",
  "version",
  "platform",
  "runtime",
  "zach-agent",
  "agent-core",
].join(" ");

export function profileMatchesQuery(profile: ProviderProfileDto, query: string): boolean {
  return matchesQuery(
    query,
    profile.name,
    profile.id,
    profile.preset,
    profile.protocol,
    profile.baseUrl,
    ...profile.syncedModels,
    ...profile.customModels,
    ...Object.values(profile.resolvedModels).map((meta) => meta.displayName),
  );
}

export function workspaceTrustEntryMatchesQuery(
  workspaceKey: string,
  entry: WorkspaceTrustEntryDto,
  query: string,
): boolean {
  return matchesQuery(
    query,
    workspaceKey,
    ...entry.allowedTools,
    ...entry.extraDirs.flatMap((dir) => [
      dir.canonicalDir,
      dir.access,
      formatPathAccessLabel(dir.access),
    ]),
    ...entry.commandPrefixes.flatMap((rule) => [
      rule.shell,
      formatShellDisplayLabel(rule.shell),
      rule.prefix.join(" "),
    ]),
  );
}

export interface SettingsSearchMatch {
  general: boolean;
  generalAppearance: boolean;
  generalExecution: boolean;
  generalCompaction: boolean;
  generalAttachment: boolean;
  generalTerminal: boolean;
  providers: boolean;
  securityMode: boolean;
  securityProtectedPaths: boolean;
  securityWorkspaceTrust: boolean;
  about: boolean;
}

export function evaluateSettingsSearch(
  query: string,
  profiles: readonly ProviderProfileDto[],
  policy: SecurityPolicyDto | null,
): SettingsSearchMatch {
  if (tokenizeQuery(query).length === 0) {
    return {
      general: true,
      generalAppearance: true,
      generalExecution: true,
      generalCompaction: true,
      generalAttachment: true,
      generalTerminal: true,
      providers: true,
      securityMode: true,
      securityProtectedPaths: true,
      securityWorkspaceTrust: true,
      about: true,
    };
  }

  const generalAppearance = matchesQuery(query, GENERAL_APPEARANCE_KEYWORDS);
  const generalExecution = matchesQuery(query, GENERAL_EXECUTION_KEYWORDS);
  const generalCompaction = matchesQuery(query, GENERAL_COMPACTION_KEYWORDS);
  const generalAttachment = matchesQuery(query, GENERAL_ATTACHMENT_KEYWORDS);
  const generalTerminal = matchesQuery(query, GENERAL_TERMINAL_KEYWORDS);
  const general =
    generalAppearance ||
    generalExecution ||
    generalCompaction ||
    generalAttachment ||
    generalTerminal;
  const providers =
    matchesQuery(query, PROVIDERS_SECTION_KEYWORDS) ||
    profiles.some((profile) => profileMatchesQuery(profile, query));

  const securityMode = matchesQuery(query, SECURITY_MODE_KEYWORDS);
  const protectedPaths = policy?.protectedPaths ?? [];
  const securityProtectedPaths =
    matchesQuery(query, SECURITY_PROTECTED_PATHS_KEYWORDS) ||
    protectedPaths.some((pattern) => matchesQuery(query, pattern));
  const workspaceTrustEntries = Object.entries(policy?.workspaceTrust ?? {});
  const securityWorkspaceTrust =
    matchesQuery(query, SECURITY_WORKSPACE_TRUST_KEYWORDS) ||
    workspaceTrustEntries.some(([wsKey, entry]) =>
      workspaceTrustEntryMatchesQuery(wsKey, entry, query),
    );
  const about = matchesQuery(query, ABOUT_SECTION_KEYWORDS);

  return {
    general,
    generalAppearance,
    generalExecution,
    generalCompaction,
    generalAttachment,
    generalTerminal,
    providers,
    securityMode,
    securityProtectedPaths,
    securityWorkspaceTrust,
    about,
  };
}

export function collectMatchedSettingsTabs(match: SettingsSearchMatch): SettingsTabId[] {
  const tabs: SettingsTabId[] = [];
  if (match.general) tabs.push("general");
  if (match.providers) tabs.push("providers");
  if (match.securityMode || match.securityProtectedPaths || match.securityWorkspaceTrust) {
    tabs.push("security");
  }
  if (match.about) tabs.push("about");
  return tabs;
}

export interface VisitedTabsStore {
  subscribe: (listener: () => void) => () => void;
  getSnapshot: () => ReadonlySet<SettingsTabId>;
  markVisited: (tabs: readonly SettingsTabId[]) => void;
}

export function createVisitedTabsStore(initialTab: SettingsTabId): VisitedTabsStore {
  let snapshot: ReadonlySet<SettingsTabId> = new Set([initialTab]);
  const listeners = new Set<() => void>();
  return {
    subscribe(listener) {
      listeners.add(listener);
      return () => {
        listeners.delete(listener);
      };
    },
    getSnapshot() {
      return snapshot;
    },
    markVisited(tabs) {
      if (tabs.every((tab) => snapshot.has(tab))) return;
      const next = new Set(snapshot);
      for (const tab of tabs) {
        next.add(tab);
      }
      snapshot = next;
      for (const listener of listeners) {
        listener();
      }
    },
  };
}
